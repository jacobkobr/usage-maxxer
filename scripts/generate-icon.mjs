// Generates the source app icon (app-icon.png, 1024x1024) procedurally so
// the repository needs no binary design assets. Run `npm run icons` after
// changing it; that also regenerates src-tauri/icons via `tauri icon`.
import { deflateSync } from "node:zlib";
import { writeFileSync } from "node:fs";

const S = 1024;
const px = Buffer.alloc(S * S * 4);
const c = (S - 1) / 2;
const radius = 200; // background corner radius
const accent = [94, 160, 255];
const track = [70, 76, 88];
const bg = [22, 24, 29];

function inRoundedRect(x, y) {
  const m = 64;
  const lo = m + radius, hi = S - m - radius;
  const cx = Math.min(Math.max(x, lo), hi);
  const cy = Math.min(Math.max(y, lo), hi);
  return (x - cx) ** 2 + (y - cy) ** 2 <= radius ** 2 && x >= m && x <= S - m && y >= m && y <= S - m;
}

for (let y = 0; y < S; y++) {
  for (let x = 0; x < S; x++) {
    let r = 0, g = 0, b = 0, a = 0;
    const N = 2;
    for (let sy = 0; sy < N; sy++) for (let sx = 0; sx < N; sx++) {
      const fx = x + (sx + 0.5) / N, fy = y + (sy + 0.5) / N;
      if (!inRoundedRect(fx, fy)) continue;
      let col = bg;
      const dx = fx - c, dy = fy - c, d = Math.hypot(dx, dy);
      if (d >= 250 && d <= 340) {
        const ang = ((Math.atan2(dx, -dy) / (2 * Math.PI)) + 1) % 1;
        col = ang <= 0.68 ? accent : track;
      }
      r += col[0]; g += col[1]; b += col[2]; a += 255;
    }
    const n = N * N, i = (y * S + x) * 4;
    if (a > 0) {
      const k = a / 255;
      px[i] = r / k; px[i + 1] = g / k; px[i + 2] = b / k; px[i + 3] = a / n;
    }
  }
}

function crc32(buf) {
  let c = ~0;
  for (const byte of buf) {
    c ^= byte;
    for (let k = 0; k < 8; k++) c = (c >>> 1) ^ (0xedb88320 & -(c & 1));
  }
  return ~c >>> 0;
}
function chunk(type, data) {
  const len = Buffer.alloc(4); len.writeUInt32BE(data.length);
  const td = Buffer.concat([Buffer.from(type), data]);
  const crc = Buffer.alloc(4); crc.writeUInt32BE(crc32(td));
  return Buffer.concat([len, td, crc]);
}
const ihdr = Buffer.alloc(13);
ihdr.writeUInt32BE(S, 0); ihdr.writeUInt32BE(S, 4);
ihdr[8] = 8; ihdr[9] = 6; ihdr[10] = 0; ihdr[11] = 0; ihdr[12] = 0;
const raw = Buffer.alloc((S * 4 + 1) * S);
for (let y = 0; y < S; y++) px.copy(raw, y * (S * 4 + 1) + 1, y * S * 4, (y + 1) * S * 4);
const png = Buffer.concat([
  Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
  chunk("IHDR", ihdr),
  chunk("IDAT", deflateSync(raw, { level: 9 })),
  chunk("IEND", Buffer.alloc(0)),
]);
writeFileSync(new URL("../app-icon.png", import.meta.url), png);
console.log("wrote app-icon.png");
