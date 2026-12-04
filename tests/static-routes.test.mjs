import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp, writeFile, readFile, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { writeStaticRoutes } from '../scripts/static-routes.mjs';
import { pageCatalog } from '../src/page-catalog.ts';

test('one catalog creates the real router and every static-host entry, including a future product', async () => {
  const root = await mkdtemp(join(tmpdir(), 'picoli-routes-'));
  try {
    const html = '<div id="app"></div><script src="/picoli/assets/shared.js"></script>';
    await writeFile(join(root, 'index.html'), html);
    await writeStaticRoutes(root, [...pageCatalog, { path: '/ppt/' }]);
    for (const path of ['image/index.html', 'word/index.html', 'ppt/index.html', '404.html']) {
      assert.equal(await readFile(join(root, path), 'utf8'), html);
    }
    const router = await readFile(new URL('../src/router.ts', import.meta.url), 'utf8');
    assert.ok(router.includes('pageCatalog.map'));
    const workflow = await readFile(
      new URL('../.github/workflows/site.yml', import.meta.url),
      'utf8',
    );
    assert.ok(!workflow.includes('/word/') && !workflow.includes('/ppt/'));
  } finally {
    await rm(root, { recursive: true });
  }
});

test('route aliases reject duplicate, dynamic, or escaping output paths', async () => {
  for (const pages of [
    [{ path: '/../oops/' }],
    [{ path: '/task/:id/' }],
    [{ path: '/word/' }, { path: '/word/' }],
  ]) {
    await assert.rejects(writeStaticRoutes('/unused', pages), /Static product|Duplicate/);
  }
});
