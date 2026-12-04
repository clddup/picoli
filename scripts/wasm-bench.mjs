#!/usr/bin/env node
// Runs the actual web-target WASM synchronously in Node, not a browser/worker benchmark.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { readFileSync, statSync, writeFileSync } from 'node:fs';
import { cpus, platform, release, arch, totalmem } from 'node:os';
import { resolve } from 'node:path';
import { performance } from 'node:perf_hooks';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { syntheticPngs, decodeLosslessPng } from './wasm-bench-fixtures.mjs';
import { verifyPackage } from './package-wasm.mjs';

const root = fileURLToPath(new URL('../', import.meta.url));
const strengths = [0, 50, 100];
const hash = (bytes) => createHash('sha256').update(bytes).digest('hex');
const help = `Usage (from the repository root, Node 24+):
  node scripts/wasm-bench.mjs smoke
  node scripts/wasm-bench.mjs record --baseline /tmp/picoli-baseline.json
  node scripts/wasm-bench.mjs compare --baseline /tmp/picoli-baseline.json [--output /tmp/picoli-current.json]

Options:
  --wasm-package-dir DIR   Package directory (or WASM_PACKAGE_DIR; default target/wasm-pkg).
  --runs N                 Measured warm runs per image/strength (default 5; smoke 2).
  --warmups N              Untimed warmups per image/strength (default 1; at least 1).
  --max-size-percent N     Allowed per-case size increase (default 2).
  --max-size-bytes N       Absolute size allowance (default 64); use larger allowance.
  --max-time-percent N     Opt-in failure threshold for median time increases.
  --output FILE            Save a new report; existing files are never overwritten.

Smoke checks the committed size fixture with max(2%, 64 B) allowances.
Threshold options apply only to compare. Timings are advisory unless explicitly gated.
Reports contain hashes/metrics, not images. Keep them in /tmp or ignored output/.
See scripts/README.md for baseline provenance and measurement limitations.`;

export function parseArgs(args) {
  const [mode, ...rest] = args;
  if (mode === '--help' || mode === '-h') return { help: true };
  if (!['smoke', 'record', 'compare'].includes(mode)) throw new Error(help);
  const options = { mode, runs: mode === 'smoke' ? 2 : 5, warmups: 1, sizePercent: 2, sizeBytes: 64 };
  const names = { '--wasm-package-dir': 'wasmPackageDir', '--baseline': 'baseline', '--output': 'output', '--runs': 'runs', '--warmups': 'warmups', '--max-size-percent': 'sizePercent', '--max-size-bytes': 'sizeBytes', '--max-time-percent': 'timePercent' };
  const seen = new Set();
  for (let i = 0; i < rest.length; i += 2) {
    const name = names[rest[i]], value = rest[i + 1];
    if (!name || value === undefined || value.startsWith('--') || seen.has(name)) throw new Error(`Invalid or repeated option: ${rest[i]}\n${help}`);
    seen.add(name);
    if (['baseline', 'output', 'wasmPackageDir'].includes(name)) {
      options[name] = resolve(value);
    } else {
      const number = Number(value);
      if (!value.trim() || !Number.isFinite(number) || number < 0) throw new Error(`${rest[i]} must be a nonnegative finite number`);
      if (['runs', 'warmups', 'sizeBytes'].includes(name) && !Number.isSafeInteger(number)) throw new Error(`${rest[i]} must be an integer`);
      if (['runs', 'warmups'].includes(name) && (number < 1 || number > 100)) throw new Error(`${rest[i]} must be 1..100`);
      options[name] = number;
    }
  }
  if (mode !== 'smoke' && !options.baseline) throw new Error(`${mode} requires an explicit --baseline file`);
  if (mode === 'smoke' && options.baseline) throw new Error('smoke does not accept --baseline');
  if (mode !== 'compare' && ['sizePercent', 'sizeBytes', 'timePercent'].some((name) => seen.has(name))) throw new Error('Regression thresholds require compare');
  if (mode === 'record' && options.output) throw new Error('record writes --baseline; use --output only with smoke/compare');
  if (options.output && options.output === options.baseline) throw new Error('--output must not replace the baseline');
  return options;
}

export function summarize(samples) {
  assert.ok(samples.length > 0 && samples.every((n) => Number.isFinite(n) && n >= 0));
  const sorted = [...samples].sort((a, b) => a - b);
  const middle = Math.floor(sorted.length / 2);
  return { samples_ms: samples, min_ms: sorted[0], median_ms: sorted.length % 2 ? sorted[middle] : (sorted[middle - 1] + sorted[middle]) / 2, max_ms: sorted.at(-1) };
}

export function quality(reference, actual) {
  assert.equal(actual.width, reference.width, 'decoded width');
  assert.equal(actual.height, reference.height, 'decoded height');
  assert.equal(actual.pixels.length, reference.pixels.length);
  let squared = 0, maxError = 0;
  for (let i = 0; i < reference.pixels.length; i += 4) {
    assert.equal(actual.pixels[i + 3], reference.pixels[i + 3], 'alpha must stay byte-exact');
    for (let channel = 0; channel < 3; channel++) {
      const error = Math.abs(actual.pixels[i + channel] - reference.pixels[i + channel]);
      if (reference.pixels[i + 3] === 0) assert.equal(error, 0, 'transparent hidden RGB must stay byte-exact');
      squared += error * error;
      maxError = Math.max(maxError, error);
    }
  }
  const rmse = Math.sqrt(squared / (reference.width * reference.height * 3));
  assert.ok(rmse <= 64, `gross decoded RGB error: RMSE ${rmse} > 64`);
  return { rgb_rmse: rmse, rgb_max_error: maxError, alpha_exact: true, transparent_rgb_exact: true };
}

function sizeChange(previous, item, options) {
  assert.ok(Number.isSafeInteger(previous.output_bytes) && previous.output_bytes > 0, 'invalid baseline output size');
  assert.ok(Number.isSafeInteger(item.output_bytes) && item.output_bytes > 0, 'invalid current output size');
  assert.ok(item.output_bytes <= item.input_bytes, `${item.id}@${item.strength}: output larger than input`);
  const delta = item.output_bytes - previous.output_bytes;
  const allowance = Math.max(options.sizeBytes, previous.output_bytes * options.sizePercent / 100);
  return { id: item.id, strength: item.strength, size_delta_bytes: delta, size_delta_percent: delta / previous.output_bytes * 100,
    size_allowance_bytes: allowance, size_regression: delta > allowance };
}

export function checkSizeBaseline(baseline, cases) {
  assert.equal(baseline.schema_version, 1, 'unsupported size fixture schema');
  assert.equal(baseline.kind, 'picoli-wasm-size-baseline', 'not a size baseline fixture');
  assert.equal(baseline.cases.length, 15, 'size fixture must contain the fixed 15 cases');
  assert.equal(cases.length, baseline.cases.length, 'size fixture case count differs');
  const deltas = cases.map((item, index) => {
    const previous = baseline.cases[index];
    for (const key of ['id', 'strength', 'input_sha256', 'input_bytes', 'format', 'width', 'height']) {
      assert.deepEqual(item[key], previous[key], `size fixture case mismatch: ${key}`);
    }
    return sizeChange(previous, item, { sizePercent: 2, sizeBytes: 64 });
  });
  return { baseline_wasm_sha256: baseline.wasm_sha256, size_percent: 2, size_bytes: 64,
    passed: deltas.every((delta) => !delta.size_regression), deltas };
}

export function compareReports(baseline, current, options) {
  assert.equal(baseline.schema_version, 1, 'unsupported baseline schema');
  assert.equal(baseline.harness_sha256, current.harness_sha256, 'harness/fixtures changed; record a fresh baseline');
  assert.deepEqual(baseline.strengths, current.strengths, 'strengths differ');
  assert.equal(baseline.cases.length, current.cases.length, 'corpus case count differs');
  const deltas = current.cases.map((item, index) => {
    const previous = baseline.cases[index];
    for (const key of ['id', 'strength', 'input_sha256', 'decoded_input_sha256', 'input_bytes', 'format', 'width', 'height']) {
      assert.deepEqual(item[key], previous[key], `baseline case mismatch: ${key}`);
    }
    assert.ok(Number.isFinite(previous.timing?.median_ms) && previous.timing.median_ms > 0, 'invalid baseline timing');
    assert.ok(Number.isFinite(previous.quality?.rgb_rmse), 'invalid baseline quality');
    const timePercent = (item.timing.median_ms / previous.timing.median_ms - 1) * 100;
    return { ...sizeChange(previous, item, options),
      median_time_delta_percent: timePercent, time_regression: options.timePercent !== undefined && timePercent > options.timePercent,
      rgb_rmse_delta: item.quality.rgb_rmse - previous.quality.rgb_rmse };
  });
  return { baseline_git_revision: baseline.build.git_revision, baseline_wasm_sha256: baseline.build.wasm_sha256,
    size_percent: options.sizePercent, size_bytes: options.sizeBytes, time_percent: options.timePercent ?? null,
    timings_advisory: options.timePercent === undefined,
    passed: deltas.every((d) => !d.size_regression && !d.time_regression), deltas };
}

function command(name, args) {
  try { return execFileSync(name, args, { cwd: root, encoding: 'utf8', timeout: 5000, stdio: ['ignore', 'pipe', 'ignore'] }).trim(); }
  catch { return null; }
}

async function run(options) {
  // Read any baseline and reject output collisions before doing expensive work.
  const baseline = options.mode === 'compare' ? JSON.parse(readFileSync(options.baseline, 'utf8')) : null;
  const destination = options.mode === 'record' ? options.baseline : options.output;
  if (destination) {
    try { statSync(destination); throw new Error(`Refusing to overwrite existing report: ${destination}`); }
    catch (error) { if (error.code !== 'ENOENT') throw error; }
  }
  const packageDir = resolve(options.wasmPackageDir || process.env.WASM_PACKAGE_DIR || resolve(root, 'target/wasm-pkg'));
  const wasmPath = resolve(packageDir, 'picoli_wasm_bg.wasm');
  const bindingsPath = resolve(packageDir, 'picoli_wasm.js');
  let wasm;
  try { wasm = readFileSync(wasmPath); }
  catch (cause) { throw new Error(`Missing ${wasmPath}. Run bash scripts/build-wasm-package.sh or select --wasm-package-dir.`, { cause }); }
  let packageManifest = null;
  try {
    packageManifest = JSON.parse(readFileSync(resolve(packageDir, 'core-version.json'), 'utf8'));
  } catch (error) { if (error.code !== 'ENOENT') throw error; }
  if (packageManifest) await verifyPackage(packageDir, packageManifest.coreSha);
  const { initSync, compress_experimental, baseline_encode, compression_memory_plan, baseline_capabilities } = await import(pathToFileURL(bindingsPath).href);
  const setupStart = performance.now();
  const { memory } = initSync({ module: wasm });
  const setupMs = performance.now() - setupStart;
  const fixtures = [...syntheticPngs(), { id: 'photo-noise.jpg', input: readFileSync(new URL('./fixtures/photo-noise.jpg', import.meta.url)), format: 'jpeg', width: 96, height: 64 }];
  const decode = (bytes) => decodeLosslessPng(Buffer.from(baseline_encode(bytes, 'png', 0)));
  const checkHeader = (bytes, fixture) => {
    if (fixture.format === 'png') assert.deepEqual(bytes.subarray(0, 8), Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]));
    else { assert.equal(bytes.readUInt16BE(0), 0xffd8, 'JPEG SOI'); assert.equal(bytes.readUInt16BE(bytes.length - 2), 0xffd9, 'JPEG EOI'); }
    const plan = JSON.parse(compression_memory_plan(bytes));
    for (const key of ['format', 'width', 'height']) assert.equal(plan[key], fixture[key], `header ${key}`);
  };
  const cases = [];
  for (const fixture of fixtures) {
    const { input } = fixture;
    checkHeader(input, fixture);
    // Synthetic PNG source pixels have an independent Node reference; JPEG uses WASM.
    const reference = fixture.format === 'png' ? decodeLosslessPng(input) : decode(input);
    for (const strength of strengths) {
      let output, expectedHash;
      const timings = [];
      for (let run = 0; run < options.warmups + options.runs; run++) {
        const start = performance.now();
        const encoded = compress_experimental(input, strength);
        const elapsed = performance.now() - start;
        output = Buffer.from(encoded);
        const actualHash = hash(output);
        expectedHash ??= actualHash;
        assert.equal(actualHash, expectedHash, `${fixture.id}@${strength}: nondeterministic output`);
        if (run >= options.warmups) timings.push(elapsed);
      }
      assert.ok(output.length <= input.length, `${fixture.id}@${strength}: output larger than input`);
      if (strength === 0) assert.deepEqual(output, input, 'strength 0 must be byte-exact');
      checkHeader(output, fixture);
      const decodedQuality = quality(reference, decode(output));
      const item = { id: fixture.id, strength, format: fixture.format, width: fixture.width, height: fixture.height,
        input_bytes: input.length, output_bytes: output.length, input_sha256: hash(input), output_sha256: expectedHash,
        decoded_input_sha256: hash(reference.pixels), quality: decodedQuality, timing: summarize(timings) };
      cases.push(item);
      console.log(`${fixture.id.padEnd(17)} s=${String(strength).padStart(3)}  ${input.length} -> ${String(output.length).padStart(5)} B  median=${item.timing.median_ms.toFixed(2)} ms  RMSE=${decodedQuality.rgb_rmse.toFixed(3)}`);
    }
  }
  const status = command('git', ['status', '--porcelain', '--untracked-files=normal']);
  const harness = Buffer.concat([readFileSync(new URL('./wasm-bench.mjs', import.meta.url)), readFileSync(new URL('./wasm-bench-fixtures.mjs', import.meta.url)), fixtures.at(-1).input]);
  const report = {
    schema_version: 1, measured_at: new Date().toISOString(), mode: options.mode,
    harness_sha256: hash(harness), strengths, runs: options.runs, warmups: options.warmups,
    build: { git_revision: packageManifest?.coreSha ?? command('git', ['rev-parse', 'HEAD']), git_dirty: packageManifest?.dirty ?? (status === null ? null : status.length > 0),
      git_status: status, wasm_sha256: hash(wasm), wasm_bytes: wasm.length, wasm_mtime: statSync(wasmPath).mtime.toISOString(),
      bindings_sha256: hash(readFileSync(bindingsPath)),
      cargo_lock_sha256: packageManifest?.build.cargoLockSha256 ?? hash(readFileSync(new URL('../Cargo.lock', import.meta.url))),
      package_manifest: packageManifest, package_directory: packageDir,
      provenance: packageManifest ? 'Package core-version.json and file digests verified; source/toolchain/flags recorded by package builder. Trust depends on package origin.'
        : 'Unmanifested existing binary; checkout revision is NOT proof of compiled-source revision. No embedded build provenance.',
      installed_tools_not_verified_build_tools: { rustc: command('rustc', ['--version']), wasm_bindgen: command('wasm-bindgen', ['--version']), wasm_opt: command('wasm-opt', ['--version']) },
      environment_not_verified_build_flags: Object.fromEntries(['RUSTFLAGS', 'CC_wasm32_unknown_unknown', 'AR_wasm32_unknown_unknown', 'CFLAGS_wasm32_unknown_unknown'].map((key) => [key, process.env[key] ?? null])) },
    environment: { node: process.version, v8: process.versions.v8, platform: platform(), release: release(), arch: arch(), cpu: cpus()[0]?.model ?? null, logical_cpus: cpus().length, total_memory_bytes: totalmem() },
    measurement: { runtime: 'Node synchronous web-target WASM; serial shared instance; not browser/workers', init_ms: setupMs,
      timed: 'compress_experimental API only, including JS/WASM transfers; excludes fixture generation, init, hashing, validation and decoding',
      linear_memory_bytes_after: memory.buffer.byteLength, memory_is_peak_rss: false, quality_decoder: 'same WASM baseline decode to lossless RGB(A) PNG, then Node zlib/unfilter; not independent',
      quality_guard: 'RGB RMSE <= 64 (gross corruption only); exact alpha and fully transparent hidden RGB; not a perceptual guarantee' },
    capabilities: JSON.parse(baseline_capabilities()), checks_passed: true, cases,
  };
  if (options.mode === 'smoke') {
    const sizeBaseline = JSON.parse(readFileSync(new URL('./fixtures/wasm-size-baseline.json', import.meta.url), 'utf8'));
    report.size_baseline = checkSizeBaseline(sizeBaseline, cases);
    for (const delta of report.size_baseline.deltas.filter((item) => item.size_regression)) {
      console.error(`${delta.id}@${delta.strength}: SIZE REGRESSION +${delta.size_delta_bytes} B exceeds ${delta.size_allowance_bytes} B allowance`);
    }
    console.log(`Committed size baseline ${report.size_baseline.passed ? 'passed' : 'FAILED'}: ${cases.length} cases, allowance max(2%, 64 B); timings advisory.`);
    if (!report.size_baseline.passed) process.exitCode = 1;
  }
  if (baseline) {
    report.comparison = compareReports(baseline, report, options);
    if (JSON.stringify(baseline.environment) !== JSON.stringify(report.environment) || baseline.runs !== report.runs || baseline.warmups !== report.warmups) {
      console.warn('Advisory: environment or repetition settings differ; timings are not directly comparable.');
    }
    for (const delta of report.comparison.deltas) {
      console.log(`${delta.id}@${delta.strength}: size ${delta.size_delta_bytes >= 0 ? '+' : ''}${delta.size_delta_bytes} B; median ${delta.median_time_delta_percent.toFixed(1)}%; RMSE delta ${delta.rgb_rmse_delta.toFixed(3)}${delta.size_regression ? ' SIZE REGRESSION' : ''}${delta.time_regression ? ' TIME REGRESSION' : ''}`);
    }
    console.log(`Comparison ${report.comparison.passed ? 'passed' : 'FAILED'}; timings ${report.comparison.timings_advisory ? 'advisory' : 'explicitly gated'}.`);
  }
  if (destination) {
    writeFileSync(destination, `${JSON.stringify(report, null, 2)}\n`, { flag: 'wx' });
    console.log(`Report: ${destination}`);
  }
  console.log(`WASM ${report.build.wasm_sha256}; checkout ${report.build.git_revision}; ${cases.length} cases passed invariant/quality checks.`);
  if (report.comparison && !report.comparison.passed) process.exitCode = 1;
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  try {
    const options = parseArgs(process.argv.slice(2));
    if (options.help) console.log(help);
    else await run(options);
  } catch (error) {
    console.error(error.stack || String(error));
    process.exitCode = 1;
  }
}
