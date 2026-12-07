import { MAX_DOCX_XML_BYTES } from './docx-archive.js';

const RELS = 'http://schemas.openxmlformats.org/package/2006/relationships';
const TYPES = 'http://schemas.openxmlformats.org/package/2006/content-types';
const MAX_PARTS = 1024;
const MAX_METADATA_BYTES = 8 * 1024 * 1024;
const unsupported = () => new Error('OPC XML 无法安全改写，已保留原图片格式。');
const namePattern = /^[A-Za-z_][A-Za-z0-9_.-]*(?::[A-Za-z_][A-Za-z0-9_.-]*)?/;

function entities(value) {
  if (/[\u0000-\u0008\u000b\u000c\u000e-\u001f￾￿]/u.test(value)) throw unsupported();
  return value.replace(/&([^;]*);|&/g, (match, entity) => {
    const predefined = { amp: '&', lt: '<', gt: '>', quot: '"', apos: "'" };
    if (Object.hasOwn(predefined, entity)) return predefined[entity];
    if (!/^#(?:[0-9]+|x[0-9a-fA-F]+)$/.test(entity || '')) throw unsupported();
    const n = entity[1] === 'x' ? parseInt(entity.slice(2), 16) : Number(entity.slice(1));
    if (!Number.isSafeInteger(n) || !(n === 9 || n === 10 || n === 13 || (n >= 32 && n <= 0xd7ff) || (n >= 0xe000 && n <= 0xfffd) || (n >= 0x10000 && n <= 0x10ffff))) throw unsupported();
    return String.fromCodePoint(n);
  });
}
const escape = value => value.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/"/g, '&quot;').replace(/'/g, '&apos;');

/** A deliberately narrow, non-expanding XML parser for flat OPC metadata only.
 * Edits target parsed attribute spans, never arbitrary document text. Unsupported
 * constructs disable conversion, not same-format image compression.
 */
function parseXml(bytes) {
  let encoding = 'utf-8';
  if ((bytes[0] === 0xff && bytes[1] === 0xfe) || (bytes[0] === 0x3c && bytes[1] === 0)) encoding = 'utf-16le';
  if ((bytes[0] === 0xfe && bytes[1] === 0xff) || (bytes[0] === 0 && bytes[1] === 0x3c)) encoding = 'utf-16be';
  const bom = bytes[0] === 0xff || bytes[0] === 0xfe || (bytes[0] === 0xef && bytes[1] === 0xbb && bytes[2] === 0xbf);
  let text;
  try { text = new TextDecoder(encoding, { fatal: true }).decode(bytes); } catch { throw unsupported(); }
  if (/[\u0000-\u0008\u000b\u000c\u000e-\u001f\ud800-\udfff￾￿]/u.test(text) || /<!\s*(?:DOCTYPE|ENTITY)/i.test(text)) throw unsupported();
  let at = 0;
  let root;
  let closed = false;
  const stack = [];
  const whitespace = () => { const start = at; while (/[\t\n\r ]/.test(text[at] || '\0')) at++; return at > start; };
  const name = () => { const n = text.slice(at).match(namePattern)?.[0]; if (!n) throw unsupported(); at += n.length; return n; };
  while (at < text.length) {
    if (whitespace()) continue;
    if (text.startsWith('<?xml ', at) && at === 0) {
      const end = text.indexOf('?>', at);
      if (end < 0) throw unsupported();
      const declaration = text.slice(at, end + 2);
      if (!/^<\?xml\s+version\s*=\s*(['"])1\.0\1(?:\s+encoding\s*=\s*(['"])[A-Za-z0-9_-]+\2)?(?:\s+standalone\s*=\s*(['"])(?:yes|no)\3)?\s*\?>$/.test(declaration)) throw unsupported();
      const declared = declaration.match(/\bencoding\s*=\s*['"]([^'"]+)['"]/)?.[1].toLowerCase().replace('-', '');
      if (declared && declared !== encoding.replace('-', '') && !(declared === 'utf16' && encoding.startsWith('utf-16'))) throw unsupported();
      at = end + 2; continue;
    }
    if (text.startsWith('<!--', at)) {
      const end = text.indexOf('-->', at + 4);
      if (end < 0 || text.slice(at + 4, end).includes('--') || text[end - 1] === '-') throw unsupported();
      at = end + 3; continue;
    }
    if (text.startsWith('</', at)) {
      const start = at;
      at += 2; const qname = name(); whitespace();
      if (text[at++] !== '>') throw unsupported();
      const node = stack.pop();
      if (!node || node.qname !== qname) throw unsupported();
      node.close = start;
      if (!stack.length) closed = true;
      continue;
    }
    if (text[at++] !== '<' || closed || stack.length > 1) throw unsupported();
    const start = at - 1;
    const qname = name();
    const attrs = new Map();
    while (true) {
      const space = whitespace();
      if (text[at] === '>' || text.startsWith('/>', at)) break;
      if (!space || attrs.size >= 64) throw unsupported();
      const key = name(); whitespace();
      if (attrs.has(key) || text[at++] !== '=') throw unsupported();
      whitespace(); const quote = text[at++];
      if (quote !== '"' && quote !== "'") throw unsupported();
      const valueStart = at;
      const end = text.indexOf(quote, at);
      if (end < 0 || text.slice(at, end).includes('<')) throw unsupported();
      // Literal attribute whitespace has XML normalization rules. Rather than
      // guess URI identity across CRLF normalization, retain the original format.
      if (/[\t\n\r]/.test(text.slice(at, end))) throw unsupported();
      const value = entities(text.slice(at, end));
      attrs.set(key, { value, start: valueStart, end }); at = end + 1;
    }
    const selfClosing = text.startsWith('/>', at);
    const close = at;
    at += selfClosing ? 2 : 1;
    const ns = new Map(stack.at(-1)?.ns);
    for (const [key, attr] of attrs) {
      if (key === 'xmlns') ns.set('', attr.value);
      else if (key.startsWith('xmlns:')) {
        const prefix = key.slice(6);
        if (prefix === 'xmlns' || prefix === 'xml' || !attr.value) throw unsupported();
        ns.set(prefix, attr.value);
      }
    }
    const split = qname.split(':');
    const namespace = ns.get(split.length === 2 ? split[0] : '');
    if (!namespace) throw unsupported();
    const node = { qname, local: split.at(-1), namespace, attrs, ns, start, close, selfClosing, children: [] };
    if (!root) root = node;
    else if (stack.length !== 1) throw unsupported();
    else root.children.push(node);
    if (root.children.length > 16384) throw unsupported();
    if (!selfClosing) stack.push(node);
    else if (node === root) closed = true;
  }
  if (!root || !closed || stack.length) throw unsupported();
  return {
    root,
    rewrite(edits) {
      const chunks = []; let previous = 0;
      for (const edit of edits.sort((a, b) => a.start - b.start)) {
        if (edit.start < previous) throw unsupported();
        chunks.push(text.slice(previous, edit.start), edit.value);
        previous = edit.end;
      }
      chunks.push(text.slice(previous));
      const rewritten = chunks.join('');
      let output;
      if (encoding === 'utf-8') output = new TextEncoder().encode((bom ? '﻿' : '') + rewritten);
      else {
        output = new Uint8Array((rewritten.length + (bom ? 1 : 0)) * 2);
        const v = new DataView(output.buffer); let offset = 0;
        if (bom) { v.setUint16(0, 0xfeff, encoding === 'utf-16le'); offset = 2; }
        for (let i = 0; i < rewritten.length; i++) v.setUint16(offset + i * 2, rewritten.charCodeAt(i), encoding === 'utf-16le');
      }
      if (output.length > MAX_DOCX_XML_BYTES) throw unsupported();
      return output;
    },
  };
}

function attributes(node, required, optional = []) {
  for (const key of node.attrs.keys()) if (key !== 'xmlns' && !key.startsWith('xmlns:') && !required.includes(key) && !optional.includes(key)) throw unsupported();
  for (const key of required) if (!node.attrs.get(key)?.value) throw unsupported();
}

/** OPC names are URI paths. Decode each segment once, reject encoded separators. */
function segments(path) {
  return path.split('/').map(segment => {
    let decoded;
    try { decoded = decodeURIComponent(segment); } catch { throw unsupported(); }
    if (/[\\/:?#\u0000-\u001f\u007f]/.test(decoded) || /%[0-9a-f]{2}/i.test(decoded)) throw unsupported();
    return decoded;
  });
}
function partKey(path) {
  const parts = segments(path.replace(/^\//, ''));
  if (parts.some(part => !part || part === '.' || part === '..')) throw unsupported();
  return parts.join('/').toLowerCase();
}
function resolveTarget(source, target) {
  if (!target || /^[A-Za-z][A-Za-z0-9+.-]*:/.test(target) || target.startsWith('//') || /[?#]/.test(target)) throw unsupported();
  const resolved = target.startsWith('/') ? [] : source.split('/').slice(0, -1);
  for (const part of segments(target.replace(/^\//, ''))) {
    if (part === '..') { if (!resolved.length) throw unsupported(); resolved.pop(); }
    else if (part !== '.') { if (!part) throw unsupported(); resolved.push(part); }
  }
  return resolved.join('/').toLowerCase();
}
const uri = path => segments(path).map(segment => encodeURIComponent(segment)).join('/');
function relativeTarget(source, destination, absolute) {
  if (absolute) return '/' + uri(destination);
  const base = source.split('/').slice(0, -1);
  const target = segments(destination);
  while (base.length && target.length && base[0].toLowerCase() === target[0].toLowerCase()) { base.shift(); target.shift(); }
  return '../'.repeat(base.length) + target.map(segment => encodeURIComponent(segment)).join('/');
}
function sourceOf(name) {
  const decoded = segments(name).join('/');
  if (decoded === '_rels/.rels') return '';
  const match = decoded.match(/^(.*\/)?_rels\/([^/]+)\.rels$/);
  if (!match) throw unsupported();
  return (match[1] || '') + match[2];
}
const attrEdit = (attr, value) => ({ start: attr.start, end: attr.end, value: escape(value) });

/** Preflight ALL relationship parts before asking the codec to change formats.
 * CRC/inflation/abort failures propagate; only unsupported XML/URI syntax falls
 * back. Limits apply to metadata parts, never to document/layout or ZIP bytes.
 */
export async function prepareOpc(archive, { signal } = {}) {
  const entries = archive.entries.filter(entry => entry.name === '[Content_Types].xml' || /\.rels$/i.test(entry.name));
  if (entries.length > MAX_PARTS || entries.some(entry => entry.size > MAX_DOCX_XML_BYTES) || entries.reduce((sum, entry) => sum + entry.size, 0) > MAX_METADATA_BYTES) return null;
  const parsed = [];
  for (const entry of entries) {
    signal?.throwIfAborted();
    const bytes = await archive.readXml(entry, { signal });
    try { parsed.push({ entry, xml: parseXml(bytes) }); } catch { return null; }
  }
  try {
    const types = parsed.find(part => part.entry.name === '[Content_Types].xml');
    if (!types || types.xml.root.local !== 'Types' || types.xml.root.namespace !== TYPES) throw unsupported();
    attributes(types.xml.root, []);
    const overrides = new Map(); const defaults = new Map();
    for (const node of types.xml.root.children) {
      if (node.namespace !== TYPES) throw unsupported();
      if (node.local === 'Override') {
        attributes(node, ['PartName', 'ContentType']);
        const path = node.attrs.get('PartName').value;
        if (!path.startsWith('/')) throw unsupported();
        const key = partKey(path);
        if (overrides.has(key)) throw unsupported();
        overrides.set(key, node);
      } else if (node.local === 'Default') {
        attributes(node, ['Extension', 'ContentType']);
        const key = node.attrs.get('Extension').value.toLowerCase();
        if (!/^[a-z0-9]+$/.test(key) || defaults.has(key)) throw unsupported();
        defaults.set(key, node.attrs.get('ContentType').value);
      } else throw unsupported();
    }
    const relationships = [];
    for (const part of parsed.filter(part => part !== types)) {
      const source = sourceOf(part.entry.name);
      if (part.xml.root.local !== 'Relationships' || part.xml.root.namespace !== RELS) throw unsupported();
      attributes(part.xml.root, []);
      const ids = new Set(); const refs = [];
      for (const node of part.xml.root.children) {
        if (node.local !== 'Relationship' || node.namespace !== RELS) throw unsupported();
        attributes(node, ['Id', 'Type', 'Target'], ['TargetMode']);
        const id = node.attrs.get('Id').value;
        if (ids.has(id)) throw unsupported();
        ids.add(id);
        const mode = node.attrs.get('TargetMode')?.value;
        if (mode === 'External') continue;
        if (mode && mode !== 'Internal') throw unsupported();
        const attr = node.attrs.get('Target');
        refs.push({ attr, key: resolveTarget(source, attr.value) });
      }
      relationships.push({ ...part, source, refs });
    }
    const used = new Set();
    for (const entry of archive.entries) {
      const parts = partKey(entry.name.replace(/\/$/, '')).split('/');
      // ZIP directories need not have explicit entries. They still occupy paths.
      for (let length = 1; length <= parts.length; length++) used.add(parts.slice(0, length).join('/'));
    }
    return {
      eligible(entry) {
        const key = partKey(entry.name);
        // A media part with its own relationships requires a second part rename;
        // conservatively keep its format instead of moving only half the pair.
        const ownRels = entry.name.replace(/([^/]+)$/, '_rels/$1.rels');
        return !used.has(partKey(ownRels)) && (overrides.get(key)?.attrs.get('ContentType').value ?? defaults.get('png')) === 'image/png';
      },
      plan(converted) {
        const renames = new Map(); const destinations = new Map(); const reserved = new Set(used);
        for (const entry of converted) {
          const base = entry.name.replace(/\.[^.]+$/, '');
          let name = base + '.jpg'; let suffix = 1;
          while (reserved.has(partKey(name))) name = `${base}-picoli-${suffix++}.jpg`;
          if (new TextEncoder().encode(name).length > 0xffff) throw unsupported();
          reserved.add(partKey(name)); renames.set(entry, name); destinations.set(partKey(entry.name), name);
        }
        const xmlReplacements = new Map();
        for (const part of relationships) {
          const edits = [];
          for (const ref of part.refs) if (destinations.has(ref.key)) edits.push(attrEdit(ref.attr, relativeTarget(part.source, destinations.get(ref.key), ref.attr.value.startsWith('/'))));
          if (edits.length) xmlReplacements.set(part.entry, part.xml.rewrite(edits));
        }
        const edits = []; const additions = [];
        const prefix = types.xml.root.qname.includes(':') ? types.xml.root.qname.split(':')[0] + ':' : '';
        for (const [entry, name] of renames) {
          const node = overrides.get(partKey(entry.name));
          if (node) {
            edits.push(attrEdit(node.attrs.get('PartName'), '/' + uri(name)), attrEdit(node.attrs.get('ContentType'), 'image/jpeg'));
          } else additions.push(`<${prefix}Override PartName="${escape('/' + uri(name))}" ContentType="image/jpeg"/>`);
        }
        if (additions.length) {
          const root = types.xml.root;
          if (root.selfClosing) edits.push({ start: root.close, end: root.close + 2, value: '>' + additions.join('') + `</${root.qname}>` });
          else edits.push({ start: root.close, end: root.close, value: additions.join('') });
        }
        if (edits.length) xmlReplacements.set(types.entry, types.xml.rewrite(edits));
        return { renames, xmlReplacements };
      },
    };
  } catch { return null; }
}
