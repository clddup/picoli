// Public deterministic pixels only, shared by real-WASM and headless UI checks.
import { deflateSync } from 'node:zlib';
import { crc32 } from '../download.js';
import { wordParts, zipParts } from './docx-fixtures.mjs';

function chunk(type, bytes) {
  const name = Buffer.from(type), out = Buffer.alloc(12 + bytes.length);
  out.writeUInt32BE(bytes.length); name.copy(out, 4); bytes.copy(out, 8);
  out.writeUInt32BE(crc32(Buffer.concat([name, bytes])), 8 + bytes.length);
  return out;
}
export function policyPng({ alpha = 255, metadata = false } = {}) {
  const header = Buffer.alloc(13); header.writeUInt32BE(192); header.writeUInt32BE(160, 4); header[8] = 8; header[9] = 6;
  const rows = [];
  for (let y = 0; y < 160; y++) {
    const row = Buffer.alloc(1 + 192 * 4);
    for (let x = 0; x < 192; x++) {
      const h = Math.imul(Math.imul(x, 0x9e37) ^ Math.imul(y, 0x85eb), 0xc2b2) >>> 0;
      const noise = ((h >>> 12) & 255) % 9, p = 1 + x * 4;
      row[p] = Math.floor(x * 230 / 192) + noise;
      row[p + 1] = Math.floor(y * 230 / 160) + noise;
      row[p + 2] = Math.floor((x + y) * 230 / 352) + noise;
      row[p + 3] = x === 0 && y === 0 ? alpha : 255;
    }
    rows.push(row);
  }
  const density = Buffer.alloc(9); density.writeUInt32BE(2835); density.writeUInt32BE(2835, 4); density[8] = 1;
  return Buffer.concat([Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]), chunk('IHDR', header), ...(metadata ? [chunk('sRGB', Buffer.from([1])), chunk('pHYs', density)] : []), chunk('IDAT', deflateSync(Buffer.concat(rows), { level: 0 })), chunk('IEND', Buffer.alloc(0))]);
}
export function policyWord(jpeg, { store = false } = {}) {
  const parts = wordParts({ jpeg, broken: false });
  parts.find(p => p.name === 'word/media/photo-noise.png').data = policyPng({ metadata: true });
  parts.push({ name: 'word/media/photo-noise.jpg', data: jpeg });
  return new File([zipParts(parts, { store })], 'mixed-policy.docx');
}
