#!/usr/bin/env node
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { copyFile, lstat, mkdir, mkdtemp, readFile, readdir, rename, rm, writeFile } from 'node:fs/promises';
import { dirname, isAbsolute, join, relative, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const recipeRoot = fileURLToPath(new URL('../', import.meta.url));
export const recipe = 'v1';
export const recipeFiles = ['scripts/build-wasm-package.sh', 'scripts/package-wasm.mjs', '.github/workflows/wasm-package.yml'];
export const wasmOptFlags = '-O3 --enable-simd --enable-bulk-memory --enable-nontrapping-float-to-int --enable-sign-ext --enable-mutable-globals --enable-multivalue --enable-reference-types';
export const licenseFiles = [
  'LICENSE', 'THIRD-PARTY-NOTICES.md', 'Cargo.lock',
  'vendor/jpeg-encoder/PATCHES.md', 'vendor/zune-jpeg/PATCHES.md', 'vendor/libdeflater/PATCHES-PICOLI.md',
  'vendor/jpeg-encoder/LICENSE-MIT', 'vendor/jpeg-encoder/LICENSE-APACHE', 'vendor/jpeg-encoder/LICENSE-IJG',
  'vendor/zune-jpeg/LICENSE-MIT', 'vendor/zune-jpeg/LICENSE-APACHE', 'vendor/zune-jpeg/LICENSE-ZLIB',
  'vendor/libdeflater/LICENSE', 'vendor/licenses/libdeflate-COPYING',
];
const bindingFiles = ['picoli_wasm.js', 'picoli_wasm_bg.wasm', 'picoli_wasm.d.ts', 'picoli_wasm_bg.wasm.d.ts'];
const packageFiles = [...bindingFiles, ...licenseFiles, 'third-party-licenses.txt', 'package.json'];
const hash = (bytes) => createHash('sha256').update(bytes).digest('hex');
const command = (cwd, executable, args) => execFileSync(executable, args, { cwd, encoding: 'utf8', maxBuffer: 32 * 1024 * 1024, stdio: ['ignore', 'pipe', 'inherit'] }).trim();
const git = (cwd, ...args) => command(cwd, 'git', args);

async function regularFile(path) {
  assert.ok((await lstat(path)).isFile(), `Package input must be a regular file: ${path}`);
  const bytes = await readFile(path);
  assert.ok(bytes.length > 0, `Empty package file: ${path}`);
  return bytes;
}

// Adapted from build-site.mjs: traverse only the locked WASM dependency graph,
// including build dependencies and nested C-library notices, never symlinks.
async function findLicenseFiles(directory, insideLicenseDirectory = false) {
  const found = [];
  for (const entry of await readdir(directory, { withFileTypes: true })) {
    const path = join(directory, entry.name);
    if (entry.isDirectory() && !entry.name.startsWith('.') && entry.name !== 'target') {
      found.push(...await findLicenseFiles(path, insideLicenseDirectory || /^licen[sc]es?$/i.test(entry.name)));
    } else if (entry.isFile() && (insideLicenseDirectory || /^(LICENSE|LICENCE|COPYING|NOTICE|COPYRIGHT)/i.test(entry.name))) {
      found.push(path);
    }
  }
  return found;
}

async function collectLicenses(source, toolchain) {
  let metadata;
  try {
    metadata = JSON.parse(command(source, 'cargo', [`+${toolchain}`, 'metadata', '--locked', '--offline', '--format-version', '1', '--filter-platform', 'wasm32-unknown-unknown']));
  } catch (cause) {
    throw new Error('Cannot collect locked WASM licenses offline. Run cargo fetch --locked first.', { cause });
  }
  const packages = new Map(metadata.packages.map((pkg) => [pkg.id, pkg]));
  const nodes = new Map(metadata.resolve.nodes.map((node) => [node.id, node]));
  const wasmPackage = metadata.packages.find((pkg) => pkg.name === 'picoli-wasm' && metadata.workspace_members.includes(pkg.id));
  assert.ok(wasmPackage, 'Cannot find workspace package picoli-wasm in Cargo metadata');
  const reachable = new Set();
  const pending = [wasmPackage.id];
  while (pending.length) {
    const id = pending.pop();
    if (reachable.has(id)) continue;
    reachable.add(id);
    const node = nodes.get(id);
    assert.ok(node, `Missing resolved WASM dependency: ${id}`);
    pending.push(...node.deps.filter((dep) => dep.dep_kinds.some(({ kind }) => kind !== 'dev')).map((dep) => dep.pkg));
  }
  const thirdPartyPackages = [...reachable].filter((id) => !metadata.workspace_members.includes(id)).map((id) => packages.get(id))
    .sort((a, b) => `${a.name}@${a.version}`.localeCompare(`${b.name}@${b.version}`, 'en'));
  const sections = [
    'Third-party licenses for the locked picoli-wasm dependency graph (wasm32-unknown-unknown).',
    'Build dependencies are included; Picoli itself is covered by the accompanying LICENSE.',
    'This software is based in part on the work of the Independent JPEG Group.',
  ];
  for (const pkg of thirdPartyPackages) {
    const directory = dirname(pkg.manifest_path);
    const paths = new Set(await findLicenseFiles(directory));
    if (pkg.license_file) {
      const path = resolve(directory, pkg.license_file);
      await regularFile(path);
      paths.add(path);
    }
    assert.ok(paths.size, `Unhandled license notices: ${pkg.name} ${pkg.version}`);
    sections.push(`\n${'='.repeat(72)}\n${pkg.name} ${pkg.version}\nLicense: ${pkg.license || 'See full notices below'}\n`);
    for (const path of [...paths].sort()) {
      const text = (await regularFile(path)).toString('utf8');
      assert.ok(text.trim(), `Empty license notice: ${pkg.name} ${pkg.version}`);
      sections.push(`--- ${relative(directory, path).replaceAll('\\', '/')} ---\n${text}`);
    }
  }
  sections.push(`\n${'='.repeat(72)}\nlibdeflate C library — vendor/licenses/libdeflate-COPYING\n${await readFile(join(source, 'vendor/licenses/libdeflate-COPYING'), 'utf8')}`);
  return `${sections.join('\n')}\n`;
}

function sourcePins(source) {
  return JSON.parse(command(source, 'python3', ['-I', '-c',
    'import json,sys,tomllib; t=tomllib.load(open(sys.argv[1],"rb")); l=tomllib.load(open(sys.argv[2],"rb")); v={p["version"] for p in l["package"] if p["name"]=="wasm-bindgen"}; assert len(v)==1; print(json.dumps({"channel":t["toolchain"]["channel"],"wasmBindgen":v.pop()}))',
    join(source, 'rust-toolchain.toml'), join(source, 'Cargo.lock')]));
}

export async function verifyPackage(directory, expectedSha, { requireClean = false, source } = {}) {
  assert.match(expectedSha || '', /^[a-f0-9]{40}$/, 'Expected a full core commit SHA');
  const manifest = JSON.parse(await regularFile(join(directory, 'core-version.json')));
  assert.equal(manifest.schemaVersion, 1, 'Unsupported package manifest schema');
  assert.equal(manifest.coreSha, expectedSha, 'Package core SHA mismatch');
  assert.equal(typeof manifest.dirty, 'boolean', 'Missing source dirty state');
  if (requireClean) assert.equal(manifest.dirty, false, 'CI packages must come from a clean source checkout');
  assert.equal(manifest.build.recipe, recipe, 'Unsupported build recipe');
  assert.match(manifest.build.recipeSha, /^[a-f0-9]{40}$/, 'Missing build recipe provenance');
  assert.equal(typeof manifest.build.recipeDirty, 'boolean', 'Missing recipe dirty state');
  assert.deepEqual(Object.keys(manifest.build.recipeFilesSha256).sort(), [...recipeFiles].sort(), 'Incomplete recipe provenance');
  for (const file of recipeFiles) {
    assert.match(manifest.build.recipeFilesSha256[file], /^[a-f0-9]{64}$/, `Missing recipe digest: ${file}`);
    if (requireClean) assert.equal(manifest.build.recipeFilesSha256[file], hash(await readFile(join(recipeRoot, file))), `Build recipe changed: ${file}`);
  }
  if (requireClean) assert.equal(manifest.build.recipeDirty, false, 'CI recipes must come from a clean tooling checkout');
  assert.match(manifest.toolchain.channel, /^\d+\.\d+\.\d+$/, 'Rust compiler must be pinned');
  assert.ok(manifest.toolchain.rustc.startsWith(`rustc ${manifest.toolchain.channel} `), 'Rust compiler does not match pin');
  assert.match(manifest.toolchain.wasmBindgen, /^wasm-bindgen \d+\.\d+\.\d+$/, 'Missing binding compiler version');
  assert.match(manifest.toolchain.wasmOpt, /version/i, 'Missing wasm-opt version');
  assert.match(manifest.toolchain.cCompiler, /clang version/i, 'The WASM C compiler must be LLVM clang');
  assert.match(manifest.toolchain.archiver, /LLVM/i, 'The WASM archiver must be LLVM');
  if (requireClean && process.env.GITHUB_REPOSITORY) assert.equal(manifest.build.sourceRepository, process.env.GITHUB_REPOSITORY, 'Package source repository mismatch');
  assert.equal(manifest.buildFlags.target, 'wasm32-unknown-unknown');
  assert.equal(manifest.buildFlags.profile, 'wasm-release');
  assert.equal(manifest.buildFlags.wasmBindgenTarget, 'web');
  assert.equal(manifest.buildFlags.wasmOpt, wasmOptFlags);
  assert.match(manifest.buildFlags.RUSTFLAGS, /target-feature=\+simd128/, 'SIMD must be enabled');
  assert.match(manifest.buildFlags.CFLAGS_wasm32_unknown_unknown, /-O3\b/);
  assert.match(manifest.buildFlags.CFLAGS_wasm32_unknown_unknown, /-msimd128\b/);
  for (const field of ['CC_wasm32_unknown_unknown', 'AR_wasm32_unknown_unknown']) assert.ok(manifest.buildFlags[field], `Missing ${field}`);
  if (requireClean) {
    assert.equal(manifest.buildFlags.RUSTFLAGS, '-C target-feature=+simd128', 'Unexpected CI Rust flags');
    assert.equal(manifest.buildFlags.CFLAGS_wasm32_unknown_unknown, '-O3 -msimd128', 'Unexpected CI LLVM flags');
  }
  assert.deepEqual(Object.keys(manifest.files).sort(), [...packageFiles].sort(), 'Incomplete package file inventory');
  for (const file of packageFiles) {
    // Every path here is recipe-owned, not taken from downloaded archive data.
    const actual = hash(await regularFile(join(directory, file)));
    assert.equal(actual, manifest.files[file], `Package digest mismatch: ${file}`);
  }
  assert.equal(manifest.wasmSha256, manifest.files['picoli_wasm_bg.wasm'], 'WASM digest mismatch');
  assert.equal(manifest.build.cargoLockSha256, manifest.files['Cargo.lock'], 'Lockfile digest mismatch');
  assert.equal(manifest.build.bindingsSha256, manifest.files['picoli_wasm.js'], 'Bindings digest mismatch');
  const pkg = JSON.parse(await readFile(join(directory, 'package.json'), 'utf8'));
  assert.equal(pkg.type, 'module');
  assert.equal(pkg.types, './picoli_wasm.d.ts');
  if (source) {
    assert.equal(git(source, 'rev-parse', 'HEAD'), expectedSha, 'Verification source SHA mismatch');
    const pins = sourcePins(source);
    assert.equal(manifest.toolchain.channel, pins.channel, 'Package toolchain pin mismatch');
    assert.equal(manifest.toolchain.wasmBindgen, `wasm-bindgen ${pins.wasmBindgen}`, 'Package binding compiler mismatch');
    assert.equal(manifest.build.cargoLockSha256, hash(await readFile(join(source, 'Cargo.lock'))), 'Package source lockfile mismatch');
  }
  // Reject extra files and symlinks, including ones hidden outside the inventory.
  async function inspect(path, prefix = '') {
    for (const entry of await readdir(path, { withFileTypes: true })) {
      const name = prefix + entry.name;
      if (entry.isDirectory()) {
        assert.ok(packageFiles.some((file) => file.startsWith(`${name}/`)), `Unexpected package directory: ${name}`);
        await inspect(join(path, entry.name), `${name}/`);
      } else {
        assert.ok(entry.isFile() && (name === 'core-version.json' || packageFiles.includes(name)), `Unexpected package entry: ${name}`);
      }
    }
  }
  await inspect(directory);
  return manifest;
}

async function assemble() {
  const source = resolve(process.env.CORE_SOURCE_DIR || recipeRoot);
  const output = resolve(process.env.WASM_PACKAGE_DIR || join(recipeRoot, 'target/wasm-pkg'));
  assert.ok(process.env.WASM_BINDGEN_DIR, 'Build through scripts/build-wasm-package.sh to establish fresh provenance');
  const bindings = resolve(process.env.WASM_BINDGEN_DIR);
  // Never permit an output directory to replace the source or the recipe tree.
  for (const protectedPath of [source, recipeRoot, bindings]) {
    const path = relative(output, protectedPath);
    assert.ok(path.startsWith('..' + '/') || isAbsolute(path), `Unsafe package output: ${output}`);
  }
  const pins = sourcePins(source);
  assert.equal(process.env.PICOLI_RUST_TOOLCHAIN, pins.channel, 'Build toolchain differs from source pin');
  const coreSha = git(source, 'rev-parse', 'HEAD');
  const dirty = git(source, 'status', '--porcelain', '--untracked-files=normal').length > 0;
  const recipeDirty = git(recipeRoot, 'status', '--porcelain', '--untracked-files=normal').length > 0;
  if (process.env.CI) {
    assert.equal(dirty, false, 'Refusing to publish a dirty CI core package');
    assert.equal(recipeDirty, false, 'Refusing to publish a dirty CI packaging recipe');
  }
  const notices = await collectLicenses(source, pins.channel);
  for (const file of licenseFiles) await regularFile(join(source, file));
  for (const file of bindingFiles) await regularFile(join(bindings, file));
  await mkdir(dirname(output), { recursive: true });
  const stage = await mkdtemp(join(dirname(output), '.wasm-pkg-'));
  try {
    for (const file of [...bindingFiles, ...licenseFiles]) {
      await mkdir(dirname(join(stage, file)), { recursive: true });
      await copyFile(join(bindingFiles.includes(file) ? bindings : source, file), join(stage, file));
    }
    await writeFile(join(stage, 'third-party-licenses.txt'), notices);
    await writeFile(join(stage, 'package.json'), `${JSON.stringify({
      name: '@picoli/wasm', version: `0.0.0-${coreSha}`, private: true, type: 'module',
      main: './picoli_wasm.js', types: './picoli_wasm.d.ts', license: 'GPL-3.0-only',
      exports: { '.': { types: './picoli_wasm.d.ts', default: './picoli_wasm.js' }, './picoli_wasm_bg.wasm': './picoli_wasm_bg.wasm', './core-version.json': './core-version.json' },
    }, null, 2)}\n`);
    const manifest = {
      schemaVersion: 1, coreSha, wasmSha256: hash(await readFile(join(stage, 'picoli_wasm_bg.wasm'))), dirty,
      toolchain: { channel: pins.channel, rustc: command(source, 'rustc', [`+${pins.channel}`, '--version']), wasmBindgen: command(source, 'wasm-bindgen', ['--version']), wasmOpt: command(source, 'wasm-opt', ['--version']),
        cCompiler: command(source, process.env.CC_wasm32_unknown_unknown, ['--version']), archiver: command(source, process.env.AR_wasm32_unknown_unknown, ['--version']) },
      buildFlags: { target: 'wasm32-unknown-unknown', profile: 'wasm-release', wasmBindgenTarget: 'web', wasmOpt: process.env.PICOLI_WASM_OPT_FLAGS,
        ...Object.fromEntries(['RUSTFLAGS', 'CC_wasm32_unknown_unknown', 'AR_wasm32_unknown_unknown', 'CFLAGS_wasm32_unknown_unknown'].map((key) => [key, process.env[key]])) },
      build: { recipe, recipeSha: git(recipeRoot, 'rev-parse', 'HEAD'), recipeDirty,
        recipeFilesSha256: Object.fromEntries(await Promise.all(recipeFiles.map(async (file) => [file, hash(await readFile(join(recipeRoot, file)))]))),
        builtAt: new Date().toISOString(),
        sourceRepository: process.env.GITHUB_REPOSITORY || git(source, 'remote', 'get-url', 'origin'),
        workflow: process.env.GITHUB_RUN_ID ? { runId: process.env.GITHUB_RUN_ID, runAttempt: process.env.GITHUB_RUN_ATTEMPT, workflowRef: process.env.GITHUB_WORKFLOW_REF } : null,
        cargoLockSha256: hash(await readFile(join(stage, 'Cargo.lock'))), bindingsSha256: hash(await readFile(join(stage, 'picoli_wasm.js'))) },
      files: Object.fromEntries(await Promise.all(packageFiles.map(async (file) => [file, hash(await readFile(join(stage, file)))]))),
    };
    await writeFile(join(stage, 'core-version.json'), `${JSON.stringify(manifest, null, 2)}\n`);
    await verifyPackage(stage, coreSha, { requireClean: Boolean(process.env.CI), source });
    await rm(output, { recursive: true, force: true });
    await rename(stage, output);
    console.log(`Packaged ${coreSha} (dirty=${dirty}) at ${output}; WASM ${manifest.wasmSha256}`);
  } finally { await rm(stage, { recursive: true, force: true }); }
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  try {
    const [mode, directory, expectedSha, clean] = process.argv.slice(2);
    if (mode === 'assemble' && !directory) await assemble();
    else if (mode === 'verify' && directory && expectedSha && (!clean || clean === '--require-clean')) {
      await verifyPackage(resolve(directory), expectedSha, { requireClean: clean === '--require-clean', source: process.env.CORE_SOURCE_DIR });
      console.log(`Verified WASM package for ${expectedSha}`);
    } else throw new Error('Usage: package-wasm.mjs assemble | verify PACKAGE_DIR CORE_SHA [--require-clean]');
  } catch (error) { console.error(error.stack || String(error)); process.exitCode = 1; }
}
