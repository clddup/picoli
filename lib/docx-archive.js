import { crc32 } from './download.js';
import { MAX_INPUT_BYTES } from './files.js';

/** Largest unambiguous classic ZIP count; 0xffff is reserved for ZIP64. */
export const MAX_DOCX_ENTRIES = 0xfffe;
/** Bound directory allocation, not the document's raw byte size. */
export const MAX_DOCX_DIRECTORY_BYTES = 16 * 1024 * 1024;
/** Per-image codec admission only. Larger images remain raw inside the document. */
export const MAX_DOCX_IMAGE_BYTES = MAX_INPUT_BYTES;
/** Bounded OPC metadata reads; never a limit on the complete document. */
export const MAX_DOCX_XML_BYTES = 1024 * 1024;

const MIME = 'application/vnd.openxmlformats-officedocument.wordprocessingml.document';
const decoder = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true });
const corrupt = () => new Error('Word 文档的 ZIP 结构损坏或不完整。');
const unsupported = () => new Error('暂不支持此 Word 文档的 ZIP 编码或扩展格式。');
const limits = () => new Error('Word 文档的文件数量或解压大小超出安全限制。');

function checkAbort(signal) {
  if (signal?.aborted) throw new DOMException('已取消处理 Word 文档。', 'AbortError');
}

function view(bytes) {
  return new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
}

function equal(a, b) {
  return a.length === b.length && a.every((value, index) => value === b[index]);
}

async function range(file, start, length, signal) {
  checkAbort(signal);
  if (!Number.isSafeInteger(start) || !Number.isSafeInteger(length) || start < 0 || length < 0 || start + length > file.size) throw corrupt();
  let bytes;
  try { bytes = new Uint8Array(await file.slice(start, start + length).arrayBuffer()); }
  catch { checkAbort(signal); throw corrupt(); }
  checkAbort(signal);
  if (bytes.length !== length) throw corrupt();
  return bytes;
}

function utf8(bytes) {
  try { return decoder.decode(bytes); } catch { throw corrupt(); }
}

function filename(bytes, flags) {
  // Without EFS only ASCII is unambiguous; do not guess a legacy code page.
  if (!(flags & 0x800) && bytes.some(byte => byte >= 128)) throw unsupported();
  const name = utf8(bytes);
  // OPC URI aliases must not turn a direct media filename into another path.
  if (/%2f/i.test(name)) throw corrupt();
  let decoded;
  try { decoded = decodeURIComponent(name); } catch { throw corrupt(); }
  for (const path of [name, decoded]) {
    const parts = path.replace(/\/$/, '').split('/');
    if (!path || /[\\:\u0000-\u001f\u007f]/.test(path) || parts.some(part => !part || part === '.' || part === '..')) throw corrupt();
  }
  return { name, key: decoded.replace(/\/$/, '').toLowerCase() };
}

function checkEncoding(flags, method, version) {
  if (flags & (1 | 0x40 | 0x2000)) throw new Error('暂不支持加密的 Word 文档。');
  // Deflate level bits, data descriptor and UTF-8 are the only supported flags.
  if (flags & ~0x80e || (method !== 0 && method !== 8) || (method === 0 && (flags & 6)) || version < 10 || version > 20 || (method === 8 && version < 20)) throw unsupported();
}

function checkExtra(bytes, start, length, nameBytes, name) {
  const end = start + length;
  const data = view(bytes);
  while (start < end) {
    if (start + 4 > end) throw corrupt();
    const tag = data.getUint16(start, true);
    const size = data.getUint16(start + 2, true);
    start += 4;
    if (start + size > end) throw corrupt();
    // ZIP64, strong encryption and WinZip AES are not classic ZIP.
    if (tag === 1 || tag === 0x17 || tag === 0x9901) throw unsupported();
    // Alternate Unicode paths must not override the validated filename.
    if (tag === 0x7075 && (size < 5 || bytes[start] !== 1 || data.getUint32(start + 1, true) !== crc32(nameBytes) || utf8(bytes.subarray(start + 5, start + size)) !== name)) throw corrupt();
    start += size;
  }
}

class StreamLimitError extends Error {}

/** Bound each chunk BEFORE retaining it; cancel on errors/abort and release locks. */
async function collect(stream, maximum, expected, signal) {
  checkAbort(signal);
  const reader = stream.getReader();
  const chunks = [];
  let size = 0;
  let finished = false;
  const abort = () => { void reader.cancel().catch(() => {}); };
  signal?.addEventListener('abort', abort, { once: true });
  try {
    while (true) {
      checkAbort(signal);
      const { value, done } = await reader.read();
      checkAbort(signal);
      if (done) break;
      if (!(value instanceof Uint8Array)) throw corrupt();
      size += value.byteLength;
      if (size > maximum) throw new StreamLimitError('Word 文档的实际解压大小超出安全限制或声明大小。');
      chunks.push(value);
    }
    if (expected !== undefined && size !== expected) throw corrupt();
    const bytes = new Uint8Array(size);
    let offset = 0;
    for (const chunk of chunks) { bytes.set(chunk, offset); offset += chunk.length; }
    finished = true;
    return bytes;
  } finally {
    signal?.removeEventListener('abort', abort);
    if (!finished) await reader.cancel().catch(() => {});
    reader.releaseLock();
  }
}

async function compress(bytes, signal) {
  checkAbort(signal);
  // Browsers without raw-deflate compression can still write safe STORE entries.
  let compressor;
  try { compressor = new CompressionStream('deflate-raw'); } catch { return null; }
  try {
    return await collect(new Blob([bytes]).stream().pipeThrough(compressor), bytes.length - 1, undefined, signal);
  } catch (error) {
    checkAbort(signal);
    // Expansion or an unavailable encoder is not a reason to lose the STORE path.
    return null;
  }
}

/**
 * Open an explicitly named .docx without inflating XML or reading the entire ZIP.
 * Direct word/media JPG/PNG entries use the image API; bounded OPC metadata has
 * an explicit XML API. Entries are opaque identity keys for this archive;
 * unsupported media and all parts not explicitly changed stay raw.
 * Legacy code-page filenames, ZIP64, encryption and ZIP padding/preambles are
 * deliberately unsupported. Known signature/macro part names are rejected, but
 * arbitrary renamed parts identifiable only by XML require caller-side content
 * sniffing. This structural layer never reads XML contents.
 */
export async function openDocx(file, { signal } = {}) {
  checkAbort(signal);
  if (!/\.docx$/i.test(file?.name || '')) throw new Error('这里只支持 .docx 文档，不支持旧版 .doc 或含宏的 .docm 文档。');
  if (!Number.isSafeInteger(file.size) || file.size < 22) throw corrupt();

  const tailStart = Math.max(0, file.size - 22 - 65535);
  const tail = await range(file, tailStart, file.size - tailStart, signal);
  const magic = tailStart === 0 ? tail.subarray(0, 8) : await range(file, 0, 8, signal);
  if ([0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1].every((byte, index) => magic[index] === byte)) {
    throw new Error('此文档已加密或使用旧版 OLE 格式，请先另存为未加密的 .docx 文档。');
  }
  const tailView = view(tail);
  let endIndex = -1;
  for (let index = tail.length - 22; index >= 0; index--) {
    if (tailView.getUint32(index, true) === 0x06054b50 && index + 22 + tailView.getUint16(index + 20, true) === tail.length) { endIndex = index; break; }
  }
  if (endIndex < 0) throw corrupt();
  const end = tail.slice(endIndex);
  const endView = view(end);
  const count = endView.getUint16(10, true);
  const directorySize = endView.getUint32(12, true);
  const directoryOffset = endView.getUint32(16, true);
  if (endView.getUint16(4, true) || endView.getUint16(6, true) || endView.getUint16(8, true) !== count) throw new Error('暂不支持分卷 Word 文档。');
  if (count === 0xffff || directorySize === 0xffffffff || directoryOffset === 0xffffffff) throw unsupported();
  if (!count || count > MAX_DOCX_ENTRIES || directorySize > MAX_DOCX_DIRECTORY_BYTES) throw limits();
  // This also rejects ZIP64 locators and central-directory digital signatures.
  if (directoryOffset + directorySize !== tailStart + endIndex || count * 46 > directorySize) throw corrupt();
  const directory = await range(file, directoryOffset, directorySize, signal);
  const directoryView = view(directory);
  const records = [];
  const keys = new Map();
  let position = 0;
  for (let index = 0; index < count; index++) {
    checkAbort(signal);
    if (position + 46 > directory.length || directoryView.getUint32(position, true) !== 0x02014b50) throw corrupt();
    const version = directoryView.getUint16(position + 6, true);
    const flags = directoryView.getUint16(position + 8, true);
    const method = directoryView.getUint16(position + 10, true);
    checkEncoding(flags, method, version);
    const crc = directoryView.getUint32(position + 16, true);
    const compressedSize = directoryView.getUint32(position + 20, true);
    const size = directoryView.getUint32(position + 24, true);
    const nameLength = directoryView.getUint16(position + 28, true);
    const extraLength = directoryView.getUint16(position + 30, true);
    const commentLength = directoryView.getUint16(position + 32, true);
    const offset = directoryView.getUint32(position + 42, true);
    if (directoryView.getUint16(position + 34, true)) throw unsupported();
    if (size === 0xffffffff || compressedSize === 0xffffffff || offset === 0xffffffff) throw unsupported();
    const length = 46 + nameLength + extraLength + commentLength;
    if (position + length > directory.length || offset + 30 > directoryOffset) throw corrupt();
    const nameBytes = directory.subarray(position + 46, position + 46 + nameLength);
    const { name, key } = filename(nameBytes, flags);
    if (keys.has(key)) throw new Error('Word 文档包含重复或冲突的文件路径。');
    if (key === '_xmlsignatures' || key.startsWith('_xmlsignatures/') || /\.sigs$/i.test(key)) throw new Error('暂不处理带数字签名的 Word 文档，以免破坏签名。');
    if (/(^|\/)(vbaproject\.bin|vbadata\.xml)$/.test(key)) throw new Error('暂不支持包含宏的 Word 文档。');
    checkExtra(directory, position + 46 + nameLength, extraLength, nameBytes, name);
    const isDirectory = name.endsWith('/');
    const isMedia = /^word\/media\/[^/]+\.(jpe?g|png)$/i.test(name) && !isDirectory;
    if ((method === 0 && size !== compressedSize) || (isDirectory && size)) throw corrupt();
    const entry = Object.freeze({ name, size, compressedSize, method });
    const record = { entry, offset, version, flags, crc, nameBytes, isDirectory, isMedia, central: directory.subarray(position, position + length) };
    records.push(record);
    keys.set(key, record);
    position += length;
  }
  if (position !== directory.length) throw corrupt();
  for (const [key] of keys) {
    const parts = key.split('/');
    for (let index = 1; index < parts.length; index++) {
      const parent = keys.get(parts.slice(0, index).join('/'));
      if (parent && !parent.isDirectory) throw corrupt();
    }
  }
  for (const name of ['[Content_Types].xml', '_rels/.rels', 'word/document.xml']) {
    const record = records.find(record => record.entry.name === name);
    if (!record || record.isDirectory || !record.entry.size) throw new Error('缺少必要的 DOCX 文档部件，无法识别为 Word 文档。');
  }

  const ordered = [...records].sort((a, b) => a.offset - b.offset);
  if (ordered[0].offset !== 0) throw unsupported();
  for (let index = 0; index < ordered.length; index++) {
    const record = ordered[index];
    const boundary = ordered[index + 1]?.offset ?? directoryOffset;
    if (record.offset + 30 > boundary) throw corrupt();
    const fixed = await range(file, record.offset, 30, signal);
    const fixedView = view(fixed);
    if (fixedView.getUint32(0, true) !== 0x04034b50 || fixedView.getUint16(4, true) !== record.version || fixedView.getUint16(6, true) !== record.flags || fixedView.getUint16(8, true) !== record.entry.method) throw corrupt();
    const nameLength = fixedView.getUint16(26, true);
    const extraLength = fixedView.getUint16(28, true);
    const headerLength = 30 + nameLength + extraLength;
    const payloadOffset = record.offset + headerLength;
    const payloadEnd = payloadOffset + record.entry.compressedSize;
    if (payloadEnd > boundary) throw corrupt();
    const variable = await range(file, record.offset + 30, nameLength + extraLength, signal);
    if (!equal(variable.subarray(0, nameLength), record.nameBytes)) throw corrupt();
    checkExtra(variable, nameLength, extraLength, record.nameBytes, record.entry.name);
    const localCrc = fixedView.getUint32(14, true);
    const localCompressed = fixedView.getUint32(18, true);
    const localSize = fixedView.getUint32(22, true);
    if (record.flags & 8) {
      if ((localCrc && localCrc !== record.crc) || (localCompressed && localCompressed !== record.entry.compressedSize) || (localSize && localSize !== record.entry.size)) throw corrupt();
      const descriptorLength = boundary - payloadEnd;
      if (descriptorLength !== 12 && descriptorLength !== 16) throw corrupt();
      const descriptor = view(await range(file, payloadEnd, descriptorLength, signal));
      const start = descriptorLength === 16 ? 4 : 0;
      if ((start && descriptor.getUint32(0, true) !== 0x08074b50) || descriptor.getUint32(start, true) !== record.crc || descriptor.getUint32(start + 4, true) !== record.entry.compressedSize || descriptor.getUint32(start + 8, true) !== record.entry.size) throw corrupt();
    } else if (payloadEnd !== boundary || localCrc !== record.crc || localCompressed !== record.entry.compressedSize || localSize !== record.entry.size) throw corrupt();
    record.localHeader = fixed;
    record.headerLength = headerLength;
    record.payloadOffset = payloadOffset;
    record.end = boundary;
  }

  const entries = Object.freeze(records.map(record => record.entry));
  const media = Object.freeze(records.filter(record => record.isMedia).map(record => record.entry));
  const byEntry = new Map(records.map(record => [record.entry, record]));
  function mediaRecord(entry) {
    const record = byEntry.get(entry);
    if (!record?.isMedia) throw new Error('只能读取或替换此文档 word/media 中的 JPG、JPEG 和 PNG 图片。');
    return record;
  }

  async function readRecord(record, maximum, readSignal) {
    checkAbort(readSignal);
    const { entry } = record;
    if (entry.size > maximum) throw limits();
    let bytes;
    if (entry.method === 0) {
      bytes = await range(file, record.payloadOffset, entry.size, readSignal);
    } else {
      let decompressor;
      try { decompressor = new DecompressionStream('deflate-raw'); } catch { throw new Error('当前浏览器不支持读取此 Word 文档的 Deflate 图片，请升级浏览器。'); }
      try {
        bytes = await collect(file.slice(record.payloadOffset, record.payloadOffset + entry.compressedSize).stream().pipeThrough(decompressor), Math.min(entry.size, MAX_DOCX_IMAGE_BYTES), entry.size, readSignal);
      } catch (error) {
        checkAbort(readSignal);
        if (error instanceof StreamLimitError) throw error;
        throw new Error('Word 文档中的图片解压失败，数据可能损坏或不完整。');
      }
    }
    checkAbort(readSignal);
    if (crc32(bytes) !== record.crc) throw new Error('Word 文档中的图片 CRC 校验失败，数据可能损坏。');
    return bytes;
  }

  async function read(entry, { signal: readSignal = signal } = {}) {
    return readRecord(mediaRecord(entry), MAX_DOCX_IMAGE_BYTES, readSignal);
  }

  /** Optional, bounded safety inspection; original XML bytes are never rewritten. */
  async function readSafetyParts({ signal: readSignal = signal } = {}) {
    const result = new Map();
    for (const name of ['[Content_Types].xml', '_rels/.rels']) {
      result.set(name, await readRecord(keys.get(name.toLowerCase()), 1024 * 1024, readSignal));
    }
    return result;
  }

  /** Read only bounded OPC relationship/type metadata, with the same CRC guarantees. */
  async function readXml(entry, { signal: readSignal = signal } = {}) {
    const record = byEntry.get(entry);
    if (!record || (entry.name !== '[Content_Types].xml' && !/\.rels$/i.test(entry.name))) throw new Error('只能读取 OPC 类型和关系 XML 部件。');
    return readRecord(record, MAX_DOCX_XML_BYTES, readSignal);
  }

  /** Return { blob, replacedNames }; metadata and renames are one atomic transaction. */
  async function replace(replacements, { signal: writeSignal = signal, renames = new Map(), xmlReplacements = new Map() } = {}) {
    checkAbort(writeSignal);
    if (!(replacements instanceof Map)) throw new Error('图片替换列表必须是 Map。');
    if (!(renames instanceof Map) || !(xmlReplacements instanceof Map)) throw new Error('OPC 替换列表必须是 Map。');
    const nextKeys = renames.size ? new Set() : null;
    if (nextKeys) for (const key of keys.keys()) {
      const parts = key.split('/');
      for (let length = 1; length <= parts.length; length++) nextKeys.add(parts.slice(0, length).join('/'));
    }
    for (const [entry, name] of renames) {
      mediaRecord(entry);
      if (!replacements.has(entry) || typeof name !== 'string' || !/^word\/media\/[^/]+\.jpg$/i.test(name)) throw new Error('无效的 OPC 图片重命名。');
      const { key } = filename(new TextEncoder().encode(name), byEntry.get(entry).flags);
      if (nextKeys.has(key)) throw new Error('Word 文档包含重复或冲突的文件路径。');
      nextKeys.add(key);
    }
    const requests = [...replacements, ...xmlReplacements];
    for (const [entry, bytes] of requests) {
      if (xmlReplacements.has(entry)) {
        if (replacements.has(entry) || !byEntry.has(entry) || (entry.name !== '[Content_Types].xml' && !/\.rels$/i.test(entry.name))) throw new Error('无效的 OPC XML 替换。');
      } else mediaRecord(entry);
      if (!(bytes instanceof Uint8Array) && !(bytes instanceof Blob)) throw new Error('替换图片必须是非空的编码字节或 Blob。');
      const size = bytes instanceof Blob ? bytes.size : bytes.length;
      if (!size) throw new Error('替换图片必须是非空的编码字节或 Blob。');
      if (size > (xmlReplacements.has(entry) ? MAX_DOCX_XML_BYTES : MAX_DOCX_IMAGE_BYTES)) throw limits();
    }
    if (!requests.length) return { blob: file, replacedNames: [] };
    const changes = new Map();
    for (const [entry, input] of requests) {
      checkAbort(writeSignal);
      const record = byEntry.get(entry);
      const atomic = renames.has(entry) || xmlReplacements.has(entry);
      // Materialize one replacement at a time. Prior results can live in browser
      // Blob storage rather than retain the entire document's image ArrayBuffers.
      const bytes = input instanceof Blob ? new Uint8Array(await input.arrayBuffer()) : input.slice();
      checkAbort(writeSignal);
      const crc = crc32(bytes);
      if (!atomic && bytes.length === entry.size && crc === record.crc && equal(bytes, await read(entry, { signal: writeSignal }))) continue;
      const compressed = record.version >= 20 ? await compress(bytes, writeSignal) : null;
      const payload = compressed ?? bytes;
      const method = compressed ? 8 : 0;
      let local = record.localHeader.slice();
      let variable = file.slice(record.offset + 30, record.payloadOffset);
      let central = record.central.slice();
      if (renames.has(entry)) {
        const nameBytes = new TextEncoder().encode(renames.get(entry));
        if (nameBytes.length > 0xffff) throw limits();
        // Alternate Unicode-path extras contain the OLD filename/CRC. Drop only
        // those fields; preserve all other extra fields and central comments.
        const stripPath = extra => {
          const fields = [];
          for (let at = 0; at < extra.length;) {
            const size = view(extra).getUint16(at + 2, true) + 4;
            if (view(extra).getUint16(at, true) !== 0x7075) fields.push(extra.subarray(at, at + size));
            at += size;
          }
          return new Blob(fields);
        };
        const originalVariable = await range(file, record.offset + 30, record.headerLength - 30, writeSignal);
        const localExtra = stripPath(originalVariable.subarray(record.nameBytes.length));
        variable = new Blob([nameBytes, localExtra]);
        view(local).setUint16(26, nameBytes.length, true);
        view(local).setUint16(28, localExtra.size, true);
        const oldView = view(central);
        const extraEnd = 46 + record.nameBytes.length + oldView.getUint16(30, true);
        const centralExtra = stripPath(central.subarray(46 + record.nameBytes.length, extraEnd));
        central = new Uint8Array(await new Blob([central.subarray(0, 46), nameBytes, centralExtra, central.subarray(extraEnd)]).arrayBuffer());
        view(central).setUint16(28, nameBytes.length, true);
        view(central).setUint16(30, centralExtra.size, true);
      }
      if (!atomic && local.length + variable.size + payload.length >= record.end - record.offset) continue;
      // EFS describes comments as well as names. Keep the source encoding;
      // filename admission above rejects non-ASCII renames without UTF-8 EFS.
      const flags = record.flags & ~0x0e;
      const localView = view(local);
      localView.setUint16(6, flags, true);
      localView.setUint16(8, method, true);
      localView.setUint32(14, crc, true);
      localView.setUint32(18, payload.length, true);
      localView.setUint32(22, bytes.length, true);
      const centralView = view(central);
      centralView.setUint16(8, flags, true);
      centralView.setUint16(10, method, true);
      centralView.setUint32(16, crc, true);
      centralView.setUint32(20, payload.length, true);
      centralView.setUint32(24, bytes.length, true);
      changes.set(record, { blob: new Blob([local, variable, payload]), central });
    }
    checkAbort(writeSignal);
    if (!changes.size) return { blob: file, replacedNames: [] };
    const parts = [];
    const offsets = new Map();
    let offset = 0;
    for (const record of ordered) {
      checkAbort(writeSignal);
      offsets.set(record, offset);
      const blob = changes.get(record)?.blob ?? file.slice(record.offset, record.end);
      parts.push(blob);
      offset += blob.size;
    }
    const nextDirectoryOffset = offset;
    for (const record of records) {
      const central = changes.get(record)?.central ?? record.central.slice();
      view(central).setUint32(42, offsets.get(record), true);
      parts.push(central);
      offset += central.length;
    }
    const nextDirectorySize = offset - nextDirectoryOffset;
    // Classic ZIP fields, not a cap on the complete document's byte length.
    if (nextDirectorySize > MAX_DOCX_DIRECTORY_BYTES || nextDirectoryOffset >= 0xffffffff) return { blob: file, replacedNames: [] };
    const nextEnd = end.slice();
    view(nextEnd).setUint32(12, nextDirectorySize, true);
    view(nextEnd).setUint32(16, nextDirectoryOffset, true);
    parts.push(nextEnd);
    checkAbort(writeSignal);
    if (offset + nextEnd.length >= file.size) return { blob: file, replacedNames: [] };
    return { blob: new Blob(parts, { type: MIME }), replacedNames: [...changes.keys()].filter(record => record.isMedia).map(record => record.entry.name) };
  }

  return Object.freeze({ entries, media, read, readSafetyParts, readXml, replace });
}
