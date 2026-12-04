import { readFile, mkdir, writeFile } from 'node:fs/promises';
import { resolve, dirname } from 'node:path';

/** Static-host aliases for one SPA, derived from its actual route catalog. */
export async function writeStaticRoutes(output, pages) {
  const paths = new Set();
  for (const { path } of pages) {
    if (path !== '/' && !/^\/(?:[a-z0-9-]+\/)+$/.test(path)) {
      throw new Error(`Static product routes must be fixed directory paths: ${path}`);
    }
    if (paths.has(path)) throw new Error(`Duplicate product route: ${path}`);
    paths.add(path);
  }
  const html = await readFile(resolve(output, 'index.html'), 'utf8');
  for (const path of paths) {
    if (path === '/') continue;
    const target = resolve(output, path.slice(1), 'index.html');
    await mkdir(dirname(target), { recursive: true });
    await writeFile(target, html);
  }
  await writeFile(resolve(output, '404.html'), html);
  await writeFile(resolve(output, '.nojekyll'), '');
}
