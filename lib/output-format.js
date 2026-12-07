/** Read the actual encoded format; extensions and MIME declarations are not evidence. */
export function imageFormat(bytes) {
  if (!(bytes instanceof Uint8Array)) return null;
  if (bytes.length >= 8 && [137, 80, 78, 71, 13, 10, 26, 10].every((v, i) => bytes[i] === v)) return 'PNG';
  if (bytes.length >= 3 && bytes[0] === 255 && bytes[1] === 216 && bytes[2] === 255) return 'JPG';
  return null;
}

export function formatDetails(format) {
  if (format === 'PNG') return { format, mime: 'image/png', extension: 'png' };
  if (format === 'JPG') return { format, mime: 'image/jpeg', extension: 'jpg' };
  throw new Error('压缩器返回了不支持的图片格式。');
}

export function normalizeOutputPolicy(policy = 'preserve') {
  if (policy !== 'preserve' && policy !== 'allow-jpeg') throw new Error('输出策略必须是 preserve 或 allow-jpeg。');
  return policy;
}
