// Small public synthetic fixtures. No sample directory or user images are read.
import assert from 'node:assert/strict';
import { deflateSync, inflateSync } from 'node:zlib';

const signature = Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]);

function crc32(bytes) {
  let crc = 0xffffffff;
  for (const byte of bytes) {
    crc ^= byte;
    for (let bit = 0; bit < 8; bit++) crc = (crc >>> 1) ^ ((crc & 1) ? 0xedb88320 : 0);
  }
  return (crc ^ 0xffffffff) >>> 0;
}

function chunk(type, data) {
  const name = Buffer.from(type);
  const bytes = Buffer.alloc(data.length + 12);
  bytes.writeUInt32BE(data.length);
  name.copy(bytes, 4);
  data.copy(bytes, 8);
  bytes.writeUInt32BE(crc32(Buffer.concat([name, data])), data.length + 8);
  return bytes;
}

export function syntheticPngs() {
  const width = 96, height = 64;
  return ['photo-noise', 'gradient', 'lines', 'alpha-flat'].map((id) => {
    let seed = 0x5049434f;
    const random = () => {
      seed ^= seed << 13; seed ^= seed >>> 17; seed ^= seed << 5;
      return (seed >>> 0) / 0x100000000;
    };
    const rows = Buffer.alloc(height * (1 + width * 4));
    const clamp = (n) => Math.max(0, Math.min(255, Math.round(n)));
    for (let y = 0; y < height; y++) {
      for (let x = 0; x < width; x++) {
        let rgba;
        if (id === 'photo-noise') {
          const noise = (random() - 0.5) * 48;
          rgba = [clamp(35 + x * 1.7 + noise), clamp(50 + y * 2.3 + noise), clamp(110 + (x - y) * 0.6 + noise), 255];
        } else if (id === 'gradient') {
          rgba = [Math.round(x * 255 / (width - 1)), Math.round(y * 255 / (height - 1)), Math.round((x + y) * 255 / (width + height - 2)), 255];
        } else if (id === 'lines') {
          rgba = x % 11 === 0 || y % 13 === 0 || x === y ? [15, 25, 35, 255] : [245, 242, 230, 255];
        } else {
          // Include hidden RGB at alpha=0 and intermediate alpha values.
          rgba = [x < 48 ? 45 : 205, y < 32 ? 80 : 180, 120, [0, 64, 128, 255][Math.floor(x / 24)]];
        }
        rows.set(rgba, y * (1 + width * 4) + 1 + x * 4);
      }
    }
    const header = Buffer.alloc(13);
    header.writeUInt32BE(width); header.writeUInt32BE(height, 4);
    header[8] = 8; header[9] = 6;
    // As in web/tests/wasm-smoke.mjs: level 0 gives stable, unoptimized inputs.
    const input = Buffer.concat([signature, chunk('IHDR', header), chunk('IDAT', deflateSync(rows, { level: 0 })), chunk('IEND', Buffer.alloc(0))]);
    return { id: `${id}.png`, input, format: 'png', width, height };
  });
}

// Decode the noninterlaced <=8-bit PNG returned by baseline_encode(..., 'png', 0).
// That encoder can select exact palettes/grayscale. Not a general image decoder
// or the app's header parser; this utility only handles this tiny fixed corpus.
export function decodeLosslessPng(bytes) {
  assert.deepEqual(bytes.subarray(0, 8), signature, 'lossless decode must return PNG');
  const width = bytes.readUInt32BE(16), height = bytes.readUInt32BE(20);
  const depth = bytes[24], color = bytes[25];
  assert.ok([1, 2, 4, 8].includes(depth), 'unsupported lossless PNG bit depth');
  const channels = { 0: 1, 2: 3, 3: 1, 4: 2, 6: 4 }[color];
  assert.ok(channels && (depth === 8 || color === 0 || color === 3), 'unsupported lossless PNG color type');
  assert.equal(bytes[28], 0, 'lossless PNG must not be interlaced');
  assert.ok(width > 0 && width <= 96 && height > 0 && height <= 64, 'decoder is limited to the tiny corpus');
  const bytesPerPixel = Math.max(1, Math.ceil(channels * depth / 8));
  const parts = [];
  let palette, transparency;
  for (let offset = 8; offset < bytes.length;) {
    const length = bytes.readUInt32BE(offset);
    assert.ok(offset + length + 12 <= bytes.length, 'truncated PNG chunk');
    const type = bytes.toString('ascii', offset + 4, offset + 8);
    const data = bytes.subarray(offset + 8, offset + 8 + length);
    assert.equal(crc32(bytes.subarray(offset + 4, offset + 8 + length)), bytes.readUInt32BE(offset + 8 + length), 'PNG CRC');
    if (type === 'IDAT') parts.push(data);
    if (type === 'PLTE') palette = data;
    if (type === 'tRNS') transparency = data;
    offset += length + 12;
  }
  const stride = Math.ceil(width * channels * depth / 8);
  const raw = inflateSync(Buffer.concat(parts), { maxOutputLength: height * (stride + 1) });
  assert.equal(raw.length, height * (stride + 1));
  const pixels = Buffer.alloc(width * height * 4);
  let previous = Buffer.alloc(stride);
  const paeth = (a, b, c) => {
    const p = a + b - c, da = Math.abs(p - a), db = Math.abs(p - b), dc = Math.abs(p - c);
    return da <= db && da <= dc ? a : db <= dc ? b : c;
  };
  for (let y = 0; y < height; y++) {
    const filter = raw[y * (stride + 1)];
    assert.ok(filter <= 4, 'unknown PNG filter');
    const row = Buffer.from(raw.subarray(y * (stride + 1) + 1, (y + 1) * (stride + 1)));
    for (let i = 0; i < stride; i++) {
      const a = i >= bytesPerPixel ? row[i - bytesPerPixel] : 0;
      const b = previous[i], c = i >= bytesPerPixel ? previous[i - bytesPerPixel] : 0;
      row[i] = (row[i] + [0, a, b, Math.floor((a + b) / 2), paeth(a, b, c)][filter]) & 255;
    }
    for (let x = 0; x < width; x++) {
      const src = x * channels, dst = (y * width + x) * 4;
      const sample = depth === 8 ? row[src] : (row[Math.floor(x * depth / 8)] >>> (8 - depth - (x * depth % 8))) & ((1 << depth) - 1);
      let rgba;
      if (color === 3) {
        assert.ok(palette && sample * 3 + 2 < palette.length, 'invalid palette index');
        rgba = [palette[sample * 3], palette[sample * 3 + 1], palette[sample * 3 + 2], transparency?.[sample] ?? 255];
      } else if (color === 0 || color === 4) {
        const gray = sample * 255 / ((1 << depth) - 1);
        rgba = [gray, gray, gray, color === 4 ? row[src + 1] : transparency && sample === transparency.readUInt16BE(0) ? 0 : 255];
      } else {
        const transparent = transparency && [0, 1, 2].every((c) => row[src + c] === transparency.readUInt16BE(c * 2));
        rgba = [row[src], row[src + 1], row[src + 2], color === 6 ? row[src + 3] : transparent ? 0 : 255];
      }
      pixels.set(rgba, dst);
    }
    previous = row;
  }
  return { width, height, pixels };
}
