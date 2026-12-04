import { readFile, copyFile, mkdir, lstat, rm, writeFile } from 'node:fs/promises';
import { createHash } from 'node:crypto';
import { execFileSync } from 'node:child_process';
import { resolve, dirname, relative } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = fileURLToPath(new URL('../', import.meta.url));
const source = resolve(
  process.env.CORE_PACKAGE_DIR || process.argv[2] || resolve(root, '../picoli/target/wasm-pkg'),
);
const pinned = JSON.parse(await readFile(resolve(root, 'core-ref.json'), 'utf8'));
const manifest = JSON.parse(await readFile(resolve(source, 'core-version.json'), 'utf8'));
if (manifest.coreSha !== pinned.coreSha || manifest.build?.recipe !== pinned.recipe) {
  throw new Error('The WASM package does not match core-ref.json.');
}
if (process.env.CI && (manifest.dirty || manifest.build?.recipeDirty)) {
  throw new Error('CI cannot publish a package built from dirty core/tooling sources.');
}
const bindings = new Set([
  'picoli_wasm.js',
  'picoli_wasm_bg.wasm',
  'picoli_wasm.d.ts',
  'picoli_wasm_bg.wasm.d.ts',
  'package.json',
]);
for (const required of [
  ...bindings,
  'LICENSE',
  'THIRD-PARTY-NOTICES.md',
  'third-party-licenses.txt',
]) {
  if (!Object.hasOwn(manifest.files ?? {}, required))
    throw new Error(`Missing package file: ${required}`);
}
for (const [name, digest] of Object.entries(manifest.files)) {
  const path = resolve(source, name);
  if (
    relative(source, path).startsWith('..') ||
    name.includes('\\') ||
    !(await lstat(path)).isFile()
  ) {
    throw new Error(`Invalid package path: ${name}`);
  }
  const bytes = await readFile(path);
  if (createHash('sha256').update(bytes).digest('hex') !== digest)
    throw new Error(`Package hash mismatch: ${name}`);
}
const pkg = resolve(root, 'lib/pkg');
await rm(pkg, { recursive: true, force: true });
await mkdir(pkg, { recursive: true });
for (const name of Object.keys(manifest.files)) {
  const target = bindings.has(name) ? resolve(pkg, name) : resolve(root, 'public', name);
  await mkdir(dirname(target), { recursive: true });
  await copyFile(resolve(source, name), target);
}
for (const directory of [pkg, resolve(root, 'public')]) {
  await copyFile(resolve(source, 'core-version.json'), resolve(directory, 'core-version.json'));
}
const git = (...args) => execFileSync('git', args, { cwd: root, encoding: 'utf8' }).trim();
await writeFile(
  resolve(root, 'public/version.json'),
  JSON.stringify(
    {
      siteSha: process.env.GITHUB_SHA || git('rev-parse', 'HEAD'),
      siteDirty: Boolean(git('status', '--porcelain')),
      coreSha: manifest.coreSha,
      coreDirty: manifest.dirty,
      wasmSha256: manifest.wasmSha256,
      buildTimestamp: new Date().toISOString(),
    },
    null,
    2,
  ) + '\n',
);
console.log(`Prepared core ${manifest.coreSha.slice(0, 7)} (${manifest.wasmSha256.slice(0, 12)}).`);
