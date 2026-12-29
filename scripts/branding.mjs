#!/usr/bin/env node
// NOIR's icons, all made from ONE file: assets/branding/noir-icon-source.png, the logo exactly as it
// was supplied (never edited; its SHA-256 is pinned in noir-icon-source.sha256).
//
//   node scripts/branding.mjs            write every derived icon from the source
//   node scripts/branding.mjs --verify   check them without writing (npm run verify:branding)
//
// What is made, and where it is used:
//   src-tauri/icons/{32x32,64x64,128x128,128x128@2x,icon}.png   Linux package icons (hicolor sizes), window icon
//   src-tauri/icons/icon.ico                                    Windows: the .exe, the installer and uninstaller,
//                                                               Start Menu and taskbar shortcuts, the window.
//                                                               Layers 16, 24, 32, 48, 64, 128 and 256 px.
//   src-tauri/icons/icon.icns                                   macOS (made by `tauri icon`; not a release target)
//   public/noir-icon-{32,64,128,256}.png                        the interface and the favicon
//
// The source must be a square PNG with transparency. A source that is not square is placed,
// centred and unscaled, on a transparent square canvas of its longer side (never stretched or cropped).
// Needs ImageMagick (`convert`, `compare`, `identify`).
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, copyFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const rel = (p) => path.join(root, p);
const SOURCE = rel('assets/branding/noir-icon-source.png');
const PIN = rel('assets/branding/noir-icon-source.sha256');
const verify = process.argv.includes('--verify');

export const PNG_SIZES = [
  ['src-tauri/icons/32x32.png', 32],
  ['src-tauri/icons/64x64.png', 64],
  ['src-tauri/icons/128x128.png', 128],
  ['src-tauri/icons/128x128@2x.png', 256],
  ['src-tauri/icons/icon.png', 512],
  ['public/noir-icon-32.png', 32],
  ['public/noir-icon-64.png', 64],
  ['public/noir-icon-128.png', 128],
  ['public/noir-icon-256.png', 256],
];
export const ICO_SIZES = [16, 24, 32, 48, 64, 128, 256];
const ICO = 'src-tauri/icons/icon.ico';
const ICNS = 'src-tauri/icons/icon.icns';

const sha256 = (file) => createHash('sha256').update(readFileSync(file)).digest('hex');
const magick = (...args) => execFileSync('convert', args, { stdio: ['ignore', 'pipe', 'pipe'] });
const dims = (file) => execFileSync('identify', ['-format', '%w %h', `${file}[0]`], { encoding: 'utf8' }).trim().split(' ').map(Number);

const problems = [];
const fail = (message) => problems.push(message);

/** PNG header: [width, height, colour type]. Reads the file itself, not ImageMagick's opinion of it. */
function pngHeader(file) {
  const b = readFileSync(file);
  if (b.readUInt32BE(0) !== 0x89504e47) throw new Error(`${file} is not a PNG`);
  return [b.readUInt32BE(16), b.readUInt32BE(20), b[25]];
}

/** The layers of an .ico: [{ width, height }]. Width and height 0 mean 256. */
export function icoLayers(file) {
  const b = readFileSync(file);
  if (b.readUInt16LE(0) !== 0 || b.readUInt16LE(2) !== 1) throw new Error(`${file} is not an .ico`);
  return Array.from({ length: b.readUInt16LE(4) }, (_, i) => {
    const at = 6 + i * 16;
    return { width: b[at] || 256, height: b[at + 1] || 256, bytes: b.readUInt32LE(at + 8) };
  });
}

/** Squares the source on a transparent canvas without scaling it (a no-op for a square source). */
function squareSource(workDir) {
  const [w, h] = dims(SOURCE);
  if (w === h) return SOURCE;
  const side = Math.max(w, h);
  const out = path.join(workDir, 'square.png');
  magick(SOURCE, '-background', 'none', '-gravity', 'center', '-extent', `${side}x${side}`, `PNG32:${out}`);
  return out;
}

/** A resized copy of the squared source, kept as 32-bit RGBA. */
function resized(src, size, out) {
  magick(src, '-colorspace', 'sRGB', '-filter', 'Lanczos', '-resize', `${size}x${size}`, `PNG32:${out}`);
}

function generate(into, workDir) {
  const src = squareSource(workDir);
  for (const [file, size] of PNG_SIZES) {
    mkdirSync(path.dirname(path.join(into, file)), { recursive: true });
    resized(src, size, path.join(into, file));
  }
  const layers = ICO_SIZES.map((size) => {
    const png = path.join(workDir, `layer-${size}.png`);
    resized(src, size, png);
    return png;
  });
  mkdirSync(path.dirname(path.join(into, ICO)), { recursive: true });
  magick(...layers, path.join(into, ICO));
}

function icns(into, workDir) {
  // `tauri icon` writes every platform's set; only the .icns is taken from it
  const out = path.join(workDir, 'tauri-icon');
  execFileSync(path.join(root, 'node_modules', '.bin', 'tauri'), ['icon', path.join(workDir, 'square-1024.png'), '-o', out], { stdio: 'ignore', cwd: root });
  copyFileSync(path.join(out, 'icon.icns'), path.join(into, ICNS));
}

function checkSource() {
  if (!existsSync(SOURCE)) return fail('assets/branding/noir-icon-source.png is missing');
  const pinned = readFileSync(PIN, 'utf8').trim().split(/\s+/)[0];
  const actual = sha256(SOURCE);
  if (actual !== pinned) fail(`the logo has been changed: its SHA-256 is ${actual}, the pinned one ${pinned}. It must stay exactly as supplied.`);
  const [w, h, colour] = pngHeader(SOURCE);
  if (colour !== 6) fail(`the logo should be an RGBA PNG (colour type 6), it is ${colour}`);
  return { w, h };
}

function checkGenerated(workDir, fresh) {
  for (const [file, size] of PNG_SIZES) {
    const at = rel(file);
    if (!existsSync(at)) {
      fail(`${file} is missing (run npm run branding)`);
      continue;
    }
    const [w, h, colour] = pngHeader(at);
    if (w !== size || h !== size) fail(`${file} is ${w}x${h}, it should be ${size}x${size}`);
    if (colour !== 6) fail(`${file} has no alpha channel`);
    const diff = rmse(at, path.join(fresh, file));
    if (diff > 0.01) fail(`${file} does not match the logo (RMSE ${diff.toFixed(4)})`);
  }
  if (!existsSync(rel(ICO))) fail(`${ICO} is missing`);
  else {
    const layers = icoLayers(rel(ICO));
    const have = layers.map((l) => `${l.width}x${l.height}`).sort();
    const want = ICO_SIZES.map((s) => `${s}x${s}`).sort();
    if (JSON.stringify(have) !== JSON.stringify(want)) fail(`${ICO} has layers ${have.join(', ')}; it should have ${want.join(', ')}`);
    // every layer, rendered, must be the logo at that size
    for (const [index, layer] of layers.entries()) {
      const out = path.join(workDir, `ico-${layer.width}.png`);
      magick(`${rel(ICO)}[${index}]`, `PNG32:${out}`);
      const reference = path.join(workDir, `layer-${layer.width}.png`);
      const diff = rmse(out, reference);
      if (diff > 0.02) fail(`the ${layer.width} px layer of ${ICO} does not match the logo (RMSE ${diff.toFixed(4)})`);
    }
  }
  if (!existsSync(rel(ICNS)) || readFileSync(rel(ICNS)).subarray(0, 4).toString() !== 'icns') fail(`${ICNS} is missing or is not an icns file`);
}

/** Root-mean-square difference between two images, 0 (identical) to 1. */
function rmse(a, b) {
  try {
    execFileSync('compare', ['-metric', 'RMSE', a, b, 'null:'], { stdio: ['ignore', 'pipe', 'pipe'] });
    return 0;
  } catch (e) {
    // `compare` prints "12.3 (0.00019)" on stderr and exits 1 when the images differ
    const m = String(e.stderr).match(/\(([\d.e+-]+)\)/);
    if (!m) throw new Error(`compare failed: ${e.stderr}`);
    return Number(m[1]);
  }
}

function checkUses() {
  const conf = JSON.parse(readFileSync(rel('src-tauri/tauri.conf.json'), 'utf8'));
  for (const icon of conf.bundle?.icon ?? []) if (!existsSync(rel(path.join('src-tauri', icon)))) fail(`tauri.conf.json lists ${icon}, which does not exist`);
  const listed = new Set(conf.bundle?.icon ?? []);
  for (const need of ['icons/icon.ico', 'icons/icon.png']) if (!listed.has(need)) fail(`tauri.conf.json bundle.icon should list ${need}`);
  const html = readFileSync(rel('index.html'), 'utf8');
  if (/icon\.svg/.test(html)) fail('index.html still uses the old icon.svg');
}

const workDir = mkdtempSync(path.join(tmpdir(), 'noir-branding-'));
try {
  const src = checkSource();
  if (problems.length === 0 || !verify) {
    if (!verify) {
      // the squared source is also handed to `tauri icon` (1024 px)
      const squared = squareSource(workDir);
      resized(squared, 1024, path.join(workDir, 'square-1024.png'));
      generate(root, workDir);
      icns(root, workDir);
      console.log(`wrote ${PNG_SIZES.length} PNGs, ${ICO} (${ICO_SIZES.join(', ')}) and ${ICNS} from the ${src.w}x${src.h} logo (SHA-256 ${sha256(SOURCE).slice(0, 12)}...)`);
    } else {
      const fresh = path.join(workDir, 'fresh');
      generate(fresh, workDir);
      checkGenerated(workDir, fresh);
      checkUses();
    }
  }
} finally {
  rmSync(workDir, { recursive: true, force: true });
}

if (verify) {
  if (problems.length) {
    for (const p of problems) console.error(`  x ${p}`);
    console.error(`branding: ${problems.length} problem(s)`);
    process.exit(1);
  }
  console.log(`branding ok: the logo is byte-identical to its pin; ${PNG_SIZES.length} PNGs, ${ICO} layers ${ICO_SIZES.join('/')}, ${ICNS}; every file matches the logo`);
}
