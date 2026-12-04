import test from 'node:test';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { versionPageAssets } from './site-html.mjs';
const sha = 'a'.repeat(40);

test('image page keeps its upload/processing UI and links to a separate Word page', async () => {
  const html = await readFile(new URL('../web/index.html', import.meta.url), 'utf8');
  const output = versionPageAssets(html, 'index.html', sha);
  assert.ok(output.includes(`"./assets/${sha}/app.js"`));
  assert.ok(output.includes('href="./word/"'));
  assert.ok(output.includes('accept="image/jpeg,image/png,.jpg,.jpeg,.png"'));
  assert.ok(!output.includes('id="document-detail"'));
});

test('Word page keeps its public directory and points to shared versioned assets', async () => {
  const html = await readFile(new URL('../web/word/index.html', import.meta.url), 'utf8');
  const output = versionPageAssets(html, 'word/index.html', sha);
  for (const path of ['styles.css','favicon.svg','word/styles.css','word/app.js']) assert.ok(output.includes(`"../assets/${sha}/${path}"`), path);
  assert.ok(output.includes('href="../"'));
  assert.ok(output.includes('href="../LICENSE"'));
  assert.ok(!output.includes('id="original-image"'));
  assert.ok(output.includes('id="document-detail"'));
});

test('asset rewriting rejects unknown pages, missing assets and invalid revisions', () => {
  assert.throws(() => versionPageAssets('', 'index.html', sha), /Missing HTML/);
  assert.throws(() => versionPageAssets('', 'other.html', sha), /Unknown static/);
  assert.throws(() => versionPageAssets('', 'index.html', 'main'), /revision/);
});
