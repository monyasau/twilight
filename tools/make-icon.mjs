// Generates assets/twilight.ico: a two-tone "twilight disc" (day fading into night).
// Run with: node tools/make-icon.mjs
import { writeFileSync, mkdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const SIZES = [16, 32, 48];

const DAY_TOP = [247, 183, 51];
const DAY_MID = [238, 137, 66];
const NIGHT_TOP = [45, 58, 94];
const NIGHT_BOTTOM = [20, 26, 46];
const GLOW = [255, 219, 140];

const mix = (a, b, t) => a.map((v, i) => v + (b[i] - v) * t);

function render(size) {
  const cx = (size - 1) / 2;
  const cy = (size - 1) / 2;
  const radius = size / 2 - Math.max(0.75, size / 12);
  const glowBand = Math.max(1, size / 12);
  const px = Buffer.alloc(size * size * 4);

  for (let y = 0; y < size; y++) {
    for (let x = 0; x < size; x++) {
      const dy = y - cy;
      const coverage = Math.max(0, Math.min(1, radius + 0.5 - Math.hypot(x - cx, dy)));
      let rgb = [0, 0, 0];
      if (coverage > 0) {
        const t = (y - (cy - radius)) / (2 * radius);
        rgb = t < 0.5 ? mix(DAY_TOP, DAY_MID, t * 2) : mix(NIGHT_TOP, NIGHT_BOTTOM, (t - 0.5) * 2);
        const glow = Math.max(0, 1 - Math.abs(dy) / glowBand);
        if (glow > 0) rgb = mix(rgb, GLOW, glow * 0.85);
      }
      const i = (y * size + x) * 4;
      px[i] = rgb[2];
      px[i + 1] = rgb[1];
      px[i + 2] = rgb[0];
      px[i + 3] = Math.round(255 * coverage);
    }
  }
  return px;
}

function toBitmap(size) {
  const pixels = render(size);
  const stride = size * 4;
  const xor = Buffer.alloc(stride * size);
  for (let y = 0; y < size; y++) {
    const src = (size - 1 - y) * stride; // BMP rows are bottom-up
    pixels.copy(xor, y * stride, src, src + stride);
  }
  const and = Buffer.alloc(Math.ceil(size / 32) * 4 * size); // zeroed: transparency comes from alpha

  const header = Buffer.alloc(40);
  header.writeUInt32LE(40, 0);
  header.writeInt32LE(size, 4);
  header.writeInt32LE(size * 2, 8);
  header.writeUInt16LE(1, 12);
  header.writeUInt16LE(32, 14);
  header.writeUInt32LE(0, 16); // BI_RGB
  header.writeUInt32LE(xor.length, 20);

  return Buffer.concat([header, xor, and]);
}

const images = SIZES.map(toBitmap);
const dir = Buffer.alloc(6 + 16 * SIZES.length);
dir.writeUInt16LE(0, 0);
dir.writeUInt16LE(1, 2);
dir.writeUInt16LE(SIZES.length, 4);

let offset = dir.length;
SIZES.forEach((size, i) => {
  const entry = 6 + i * 16;
  dir.writeUInt8(size, entry);
  dir.writeUInt8(size, entry + 1);
  dir.writeUInt8(0, entry + 2);
  dir.writeUInt8(0, entry + 3);
  dir.writeUInt16LE(1, entry + 4);
  dir.writeUInt16LE(32, entry + 6);
  dir.writeUInt32LE(images[i].length, entry + 8);
  dir.writeUInt32LE(offset, entry + 12);
  offset += images[i].length;
});

const out = join(dirname(fileURLToPath(import.meta.url)), "..", "assets", "twilight.ico");
mkdirSync(dirname(out), { recursive: true });
writeFileSync(out, Buffer.concat([dir, ...images]));
console.log(`wrote ${out} (${SIZES.join(", ")} px, ${offset} bytes)`);
