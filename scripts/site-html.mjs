import { posix } from 'node:path';

const pageAssets = {
  'index.html': ['./styles.css', './app.js', './favicon.svg'],
  'word/index.html': ['../styles.css', './styles.css', './app.js', '../favicon.svg'],
};

/** Keep subpages public while their JS/CSS share the same versioned asset tree. */
export function versionPageAssets(html, page, revision) {
  if (!/^[a-f0-9]{40}$/i.test(revision)) throw new Error('Expected a full asset revision.');
  if (!Object.hasOwn(pageAssets, page)) throw new Error(`Unknown static page: ${page}`);
  for (const url of pageAssets[page]) {
    if (!html.includes(`"${url}"`)) throw new Error(`Missing HTML asset reference: ${page}: ${url}`);
    const asset = posix.normalize(posix.join(posix.dirname(page), url));
    const relative = posix.relative(posix.dirname(page), `assets/${revision}/${asset}`);
    const versioned = relative.startsWith('.') ? relative : `./${relative}`;
    html = html.replaceAll(`"${url}"`, `"${versioned}"`);
  }
  return html;
}
