export const MAX_INPUT_BYTES = 256 * 1024 * 1024;

const JPEG_SOF = new Set([0xc0, 0xc1, 0xc2, 0xc3, 0xc5, 0xc6, 0xc7, 0xc9, 0xca, 0xcb, 0xcd, 0xce, 0xcf]);
const HEADER_SCAN_BYTES = 1024 * 1024;

function dimensions(width, height) {
  if (width > 0 && height > 0 && Number.isSafeInteger(width * height)) return { width, height };
  return undefined;
}

/** Read JPEG frame markers without decoding pixels or retaining the whole file.
 * Very long/malformed headers stay unknown and are scheduled conservatively;
 * only the Rust decoder decides whether an input is actually supported/valid.
 */
async function jpegDimensions(file) {
  const limit = Math.min(file.size, HEADER_SCAN_BYTES);
  let window = new Uint8Array();
  let windowStart = -1;
  const read = async (offset, length) => {
    if (offset + length > limit) return null;
    if (offset < windowStart || offset + length > windowStart + window.length) {
      windowStart = offset;
      window = new Uint8Array(await file.slice(offset, Math.min(limit, offset + 4096)).arrayBuffer());
    }
    if (offset + length > windowStart + window.length) return null;
    return window.subarray(offset - windowStart, offset - windowStart + length);
  };
  let offset = 2;
  while (offset < limit) {
    let marker = await read(offset, 2);
    if (!marker || marker[0] !== 0xff) return undefined;
    while (marker[1] === 0xff) {
      marker = await read(++offset, 2);
      if (!marker) return undefined;
    }
    const type = marker[1];
    offset += 2;
    if (type === 0xda || type === 0xd9 || type === 0x00) return undefined;
    if (type === 0x01 || type === 0xd8 || (type >= 0xd0 && type <= 0xd7)) continue;
    const segment = await read(offset, 2);
    if (!segment) return undefined;
    const length = (segment[0] << 8) | segment[1];
    if (length < 2 || offset + length > file.size) return undefined;
    if (JPEG_SOF.has(type)) {
      const frame = length >= 8 ? await read(offset, 8) : null;
      return frame ? dimensions((frame[5] << 8) | frame[6], (frame[3] << 8) | frame[4]) : undefined;
    }
    offset += length;
  }
  return undefined;
}

/** Identify contents and read dimensions before queueing; never decode for preflight. */
export async function inspectFile(file) {
  if (!file.size) throw new Error('图片文件是空的。');
  if (file.size > MAX_INPUT_BYTES) throw new Error('单张图片不能超过 256 MiB。');
  const bytes = new Uint8Array(await file.slice(0, 24).arrayBuffer());
  if ([137, 80, 78, 71, 13, 10, 26, 10].every((value, index) => bytes[index] === value)) {
    const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
    const size = bytes.length >= 24 && view.getUint32(8) === 13 && view.getUint32(12) === 0x49484452
      ? dimensions(view.getUint32(16), view.getUint32(20)) : undefined;
    return { format: 'PNG', mime: 'image/png', extension: 'png', dimensions: size };
  }
  if (bytes[0] === 255 && bytes[1] === 216 && bytes[2] === 255) {
    return { format: 'JPG', mime: 'image/jpeg', extension: 'jpg', dimensions: await jpegDimensions(file) };
  }
  throw new Error('这里只支持 JPG 和 PNG 图片。');
}

export function formatBytes(bytes) {
  if (bytes < 1024) return `${bytes} B`;
  const exponent = Math.min(Math.floor(Math.log(bytes) / Math.log(1024)), 3);
  return `${(bytes / (1024 ** exponent)).toFixed(exponent > 1 ? 2 : 1)} ${['B', 'KiB', 'MiB', 'GiB'][exponent]}`;
}

/** Keep UI errors readable while callers retain the original diagnostic. */
export function readableError(message) {
  if (/[㐀-鿿]/.test(message)) return message;
  if (/memory|allocation|out of memory|budget|overflow/i.test(message)) return '设备可用内存不足，无法在浏览器中处理这张图片，请关闭其他页面或改用 CLI。';
  if (/unsupported|not supported|orientation|ICC|CMYK|bit.depth/i.test(message)) return '暂不支持这张图片的编码、色彩或方向配置。';
  if (/format error|decod|corrupt|truncat|unexpected|IHDR|invalid/i.test(message)) return '图片数据无法解码，文件可能损坏。';
  return '图片处理失败，请重试或换一张图片。';
}

export function formatDuration(milliseconds) {
  return milliseconds < 1000 ? `${Math.round(milliseconds)} ms` : `${(milliseconds / 1000).toFixed(2)} s`;
}

export function savingsPercent(before, after) {
  return before > 0 ? Math.max(0, (1 - after / before) * 100) : 0;
}

/** Output extension follows the actual format, not a potentially misleading name. */
export function outputName(name, extension) {
  const base = name.replace(/\.[^.]*$/, '').replace(/[<>:"/\\|?*\u0000-\u001f]/g, '_').trim() || 'image';
  return `${base}-picoli.${extension}`;
}

/** Ensure multiple files with the same name remain separate ZIP entries. */
export function uniqueNames(names) {
  const used = new Set();
  return names.map(name => {
    const index = name.lastIndexOf('.');
    const base = index > 0 ? name.slice(0, index) : name;
    const extension = index > 0 ? name.slice(index) : '';
    let candidate = name;
    let number = 2;
    while (used.has(candidate.toLowerCase())) candidate = `${base}-${number++}${extension}`;
    used.add(candidate.toLowerCase());
    return candidate;
  });
}
