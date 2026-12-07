import { inspectFile } from './files.js';
import { compressBatch } from './engine-client.js';
import { openDocx, MAX_DOCX_IMAGE_BYTES } from './docx-archive.js';
import { prepareOpc } from './docx-opc.js';

export const DOCX_MIME = 'application/vnd.openxmlformats-officedocument.wordprocessingml.document';
// Limit inflated images retained at once; the existing pool still budgets decoded pixels.
const BATCH_BYTES = 32 * 1024 * 1024;
const BATCH_ENTRIES = 8;

// Content types/root relationships also identify custom-named signature and
// macro parts. Inspect only these two small parts, never document/layout XML.
function safetyText(bytes) {
  let encoding = 'utf-8';
  if ((bytes[0] === 0xff && bytes[1] === 0xfe) || (bytes[0] === 0x3c && bytes[1] === 0)) encoding = 'utf-16le';
  if ((bytes[0] === 0xfe && bytes[1] === 0xff) || (bytes[0] === 0 && bytes[1] === 0x3c)) encoding = 'utf-16be';
  let text;
  try { text = new TextDecoder(encoding, { fatal: true }).decode(bytes); }
  catch { throw new Error('无法安全识别文档的类型和签名信息，暂不处理。'); }
  if (/<!\s*(DOCTYPE|ENTITY)\b/i.test(text)) throw new Error('文档包含不支持的 XML 实体声明，暂不处理。');
  const declared = text.match(/^\s*<\?xml\b[^>]*\bencoding\s*=\s*['"]([^'"]+)['"]/i)?.[1];
  if (declared && !/^utf-?(8|16|16le|16be)$/i.test(declared)) throw new Error('文档使用了不支持的 XML 字符编码。');
  return text.replace(/&([^;\s]+);/g, (_, entity) => {
    const predefined = { amp: '&', lt: '<', gt: '>', quot: '"', apos: "'" };
    if (Object.hasOwn(predefined, entity)) return predefined[entity];
    if (!/^#(?:[0-9]+|x[0-9a-f]+)$/i.test(entity)) throw new Error('文档包含不支持的 XML 实体引用，暂不处理。');
    const value = entity[1].toLowerCase() === 'x' ? parseInt(entity.slice(2), 16) : Number(entity.slice(1));
    if (!Number.isSafeInteger(value) || value <= 0 || value > 0x10ffff || (value >= 0xd800 && value <= 0xdfff)) throw new Error('文档的 XML 字符引用无效。');
    return String.fromCodePoint(value);
  });
}

/** Inspect package headers/type declarations, without decoding images or rewriting XML. */
export async function inspectDocx(file, options) {
  const archive = await openDocx(file, options);
  const parts = await archive.readSafetyParts(options);
  for (const bytes of parts.values()) {
    const text = safetyText(bytes);
    if (/digital-signature/i.test(text)) throw new Error('暂不处理带数字签名的 Word 文档，以免破坏签名。');
    if (/macroenabled|vbaproject|vbadata/i.test(text)) throw new Error('暂不支持包含宏的 Word 文档。');
  }
  const mediaCount = archive.entries.filter(entry => /^word\/media\/[^/]+$/i.test(entry.name)).length;
  return { archive, imageCount: archive.media.length, otherMediaCount: mediaCount - archive.media.length };
}

/** Compress embedded images in bounded batches; return only a complete document. */
export async function compressDocx(file, strength, {
  signal,
  archive: inspected,
  onProgress = () => {},
  imageBatch = compressBatch,
  enhanced = false,
} = {}) {
  if (!Number.isInteger(strength) || strength < 0 || strength > 100) throw new Error('压缩强度必须是 0–100 的整数。');
  signal?.throwIfAborted();
  const start = performance.now();
  const archive = inspected ?? (await inspectDocx(file, { signal })).archive;
  const stats = { total: archive.media.length, processed: 0, compressed: 0, converted: 0, skipped: 0, unchanged: 0 };
  const replacements = new Map();
  const conversions = new Map();
  const warnings = [];
  const progress = (phase, currentName = '') => onProgress({ ...stats, phase, currentName });
  const skipped = (entry, error, count = true) => {
    if (count) stats.processed++;
    stats.skipped++;
    if (warnings.length < 5) warnings.push(`${entry.name}：${error.message || '图片无法处理，已保留原样。'}`);
    progress('compressing', entry.name);
  };
  progress('reading');
  if (!stats.total) {
    stats.processed = stats.total; stats.unchanged = stats.total;
    progress('done');
    return { blob: file, milliseconds: performance.now() - start, stats, warnings };
  }
  const opc = enhanced ? await prepareOpc(archive, { signal }) : null;
  // Output metadata is advisory. Only actual encoded bytes can authorize an OPC
  // format change; never write JPEG bytes under a PNG part name.
  const formatOf = bytes => {
    if ([137, 80, 78, 71, 13, 10, 26, 10].every((value, index) => bytes[index] === value)) return 'PNG';
    if (bytes[0] === 255 && bytes[1] === 216 && bytes[2] === 255) return 'JPG';
    return null;
  };
  const runBatch = async (batch, policy, count = true) => {
    const retry = [];
    await imageBatch(batch, strength, {
      signal,
      ...(enhanced ? { outputPolicy: policy } : {}),
      onStart: item => progress('compressing', item.entry.name),
      onPhase: (item, phase) => progress(phase === 'long-running' ? phase : 'compressing', item.entry.name),
      onResult: (item, result) => {
        signal?.throwIfAborted();
        const bytes = new Uint8Array(result.buffer);
        const format = formatOf(bytes);
        const converted = item.format === 'PNG' && format === 'JPG';
        if (converted && policy === 'allow-jpeg' && opc?.eligible(item.entry) && /\.png$/i.test(item.entry.name)) {
          if (bytes.length < item.file.size) conversions.set(item.entry, new Blob([bytes], { type: 'image/jpeg' }));
          else retry.push(item);
        } else if (converted && policy === 'allow-jpeg') retry.push(item);
        else if (format === item.format) {
          if (bytes.length && bytes.length < item.file.size) replacements.set(item.entry, new Blob([bytes], { type: item.mime }));
        }
        if (count) stats.processed++;
        progress('compressing', item.entry.name);
      },
      onError: (item, error) => {
        signal?.throwIfAborted();
        skipped(item.entry, error, count);
      },
    });
    signal?.throwIfAborted();
    if (retry.length) await runBatch(retry, 'preserve', false);
  };
  for (let index = 0; index < archive.media.length;) {
    signal?.throwIfAborted();
    const batch = [];
    let retained = 0;
    while (index < archive.media.length && batch.length < BATCH_ENTRIES) {
      const entry = archive.media[index];
      if (batch.length && retained + entry.size > BATCH_BYTES) break;
      index++;
      if (entry.size > MAX_DOCX_IMAGE_BYTES) {
        skipped(entry, new Error('这张图片超过现有图片压缩器的处理范围，已保留原样。'));
        continue;
      }
      progress('reading', entry.name);
      // Archive corruption/expansion failures reject the document, not just an image.
      const bytes = await archive.read(entry, { signal });
      signal?.throwIfAborted();
      try {
        const image = new File([bytes], entry.name);
        const info = await inspectFile(image);
        signal?.throwIfAborted();
        batch.push({ entry, file: image, ...info });
        retained += entry.size;
      } catch (error) {
        signal?.throwIfAborted();
        // Corrupt/unsupported individual media must never remove that part.
        skipped(entry, error);
      }
    }
    if (!batch.length) continue;
    const convertible = enhanced && opc
      ? batch.filter(item => item.format === 'PNG' && /\.png$/i.test(item.entry.name) && opc.eligible(item.entry))
      : [];
    if (convertible.length) await runBatch(convertible, 'allow-jpeg');
    const ordinary = batch.filter(item => !convertible.includes(item));
    if (ordinary.length) await runBatch(ordinary, 'preserve');
  }
  progress('packing');
  let result;
  if (conversions.size) {
    let plan;
    try { plan = opc.plan(conversions.keys()); } catch { /* Bounded metadata growth: keep original formats. */ }
    if (plan) result = await archive.replace(new Map([...replacements, ...conversions]), { signal, ...plan });
    signal?.throwIfAborted();
    const conversionNames = new Set([...conversions.keys()].map(entry => entry.name));
    if (!result || !result.replacedNames.some(name => conversionNames.has(name))) {
      // Rare package-level fallback: recompress only rejected conversions, with
      // the same per-batch byte budget. No second buffer is retained routinely.
      const entries = [...conversions.keys()];
      conversions.clear();
      for (let index = 0; index < entries.length;) {
        const batch = []; let retained = 0;
        while (index < entries.length && batch.length < BATCH_ENTRIES) {
          const entry = entries[index];
          if (batch.length && retained + entry.size > BATCH_BYTES) break;
          index++;
          const bytes = await archive.read(entry, { signal });
          const image = new File([bytes], entry.name);
          batch.push({ entry, file: image, ...await inspectFile(image) });
          retained += entry.size;
        }
        await runBatch(batch, 'preserve', false);
      }
      progress('packing');
      result = await archive.replace(replacements, { signal });
    }
  } else result = await archive.replace(replacements, { signal });
  signal?.throwIfAborted();
  if (result.blob.size > file.size) throw new Error('文档结果大于原文件，已拒绝该结果。');
  const retainedNames = new Set(result.replacedNames);
  stats.converted = [...conversions.keys()].filter(entry => retainedNames.has(entry.name)).length;
  stats.compressed = result.replacedNames.length;
  stats.unchanged = stats.total - stats.compressed - stats.skipped;
  progress('done');
  return { blob: result.blob, milliseconds: performance.now() - start, stats, warnings };
}
