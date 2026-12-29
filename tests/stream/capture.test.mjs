// The screenshot of the film, taken from libmpv itself, and looked at.
//
// The player's screenshot shortcut ends in one libmpv command, `screenshot-to-file <file> video`, given while the film is
// paused (crates/noir-core/src/playback/service/capture.rs). The browser tests of the whole path
// (tests/e2e/screenshot.test.mjs) run on the Linux libmpv. This test runs only that command, with the same options, on the
// library `stream_probe --capture` loads, and then looks at the two pictures it wrote: with the Linux build of the probe
// that is the Linux libmpv; with `NOIR_STREAM_PROBE` and `NOIR_STREAM_LIBMPV` (scripts/windows/stream-test.sh) it is the
// Windows `libmpv-2.dll` that NOIR ships, under Wine.
//
// What this does not show: the native Save dialog, the rules Windows has for the folder a person picks, WebView2, or a
// real Windows computer. It shows that the shipped libmpv can write both kinds of picture, of the film's own size, and
// that they are the frame the film stopped on.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, statSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { after, before, describe, it } from 'node:test';
import { probeCommand, root } from './harness.mjs';

const FPS = 24;
const SIZE = { width: 640, height: 360 };
/** Brightness only: libmpv and ffmpeg smooth 4:2:0 colour differently at one-pixel edges, but not brightness. */
const BRIGHTNESS = 'format=gray';

/** Under Wine the probe is a Windows program and is given paths the way Windows writes them (`Z:` is Linux's `/`). */
const programPath = (p) => (process.env.NOIR_STREAM_WINE ? `Z:${p.replaceAll('/', '\\')}` : p);

let work;
let clip;
let shots;
let run;

function psnr(a, b, through = null) {
  const graph = through ? `[0:v]${through}[a];[1:v]${through}[b];[a][b]psnr` : 'psnr';
  const r = spawnSync('ffmpeg', ['-hide_banner', '-i', a, '-i', b, '-lavfi', graph, '-f', 'null', '-'], { encoding: 'utf8' });
  const m = /average:(inf|[\d.]+)/.exec(r.stderr);
  if (!m) throw new Error(`ffmpeg could not compare ${a} with ${b}: ${r.stderr.slice(-300)}`);
  return m[1] === 'inf' ? Infinity : Number(m[1]);
}

function sizeOf(file) {
  const r = spawnSync('ffprobe', ['-v', 'error', '-select_streams', 'v:0', '-show_entries', 'stream=width,height', '-of', 'csv=p=0', file], { encoding: 'utf8' });
  assert.equal(r.status, 0, `ffprobe could not read ${file}: ${r.stderr}`);
  const [width, height] = r.stdout.trim().split(',').map(Number);
  return { width, height };
}

/** The `PROBE capture: file=… bytes=… position=… size=WxH` lines the probe printed, by file name. */
function captured() {
  const found = {};
  for (const m of run.stdout.matchAll(/PROBE capture: file=(\S+) bytes=(\d+) position=([\d.]+) size=(\d+)x(\d+)/g)) {
    found[m[1]] = { bytes: Number(m[2]), position: Number(m[3]), width: Number(m[4]), height: Number(m[5]) };
  }
  return found;
}

/** Which frame of the clip a picture is: the nine frames around `position` are compared with it. */
function whichFrame(picture, position) {
  const first = Math.max(0, Math.round(position * FPS) - 4);
  const dir = path.join(work, 'frames');
  mkdirSync(dir, { recursive: true });
  // half a frame early, so rounding can never skip the first frame wanted
  const r = spawnSync('ffmpeg', ['-v', 'error', '-y', '-ss', String((first - 0.5) / FPS), '-i', clip, '-frames:v', '9', '-fps_mode', 'passthrough', path.join(dir, 'f-%02d.png')], { encoding: 'utf8' });
  assert.equal(r.status, 0, r.stderr);
  const scores = [];
  for (let i = 1; i <= 9; i++) scores.push({ frame: first + i - 1, brightness: psnr(picture, path.join(dir, `f-0${i}.png`), BRIGHTNESS) });
  scores.sort((a, b) => b.brightness - a.brightness);
  return { best: scores[0], runnerUp: scores[1], bestTime: scores[0].frame / FPS };
}

before(() => {
  work = mkdtempSync(path.join(tmpdir(), 'noir-capture-'));
  clip = path.join(work, 'testcard.mp4');
  const made = spawnSync(
    'ffmpeg',
    ['-y', '-v', 'error', '-f', 'lavfi', '-i', `testsrc2=duration=12:size=${SIZE.width}x${SIZE.height}:rate=${FPS}`, '-c:v', 'libx264', '-preset', 'ultrafast', '-pix_fmt', 'yuv420p', '-g', '12', clip],
    { encoding: 'utf8' },
  );
  assert.equal(made.status, 0, made.stderr);
  // a folder name with Arabic and accented letters: a Windows profile folder can have them, and libmpv has to open the path
  shots = path.join(work, 'shots-لقطات-ünï');
  mkdirSync(shots);
  const [cmd, ...pre] = probeCommand();
  const library = process.env.NOIR_STREAM_LIBMPV ?? '-';
  const r = spawnSync(cmd, [...pre, library, programPath(clip), '3', '--capture', programPath(shots)], {
    cwd: root,
    encoding: 'utf8',
    timeout: 240_000,
    // Wine hands a Windows program its arguments as UTF-8 only when it is told the locale (scripts/windows/wine-run.sh)
    env: { ...process.env, NOIR_WINE_LANG: 'C.UTF-8' },
  });
  run = { status: r.status, stdout: r.stdout ?? '', stderr: r.stderr ?? '' };
  console.log(run.stdout.split('\n').filter((l) => /^PROBE (libmpv|capture|picture|playing|resize|shutdown|PASSED|FAIL)/.test(l)).join('\n'));
});

after(() => {
  if (work) rmSync(work, { recursive: true, force: true });
});

describe('the screenshot command of the libmpv NOIR loads', () => {
  it('the probe plays, pauses, takes both pictures and shuts down cleanly', () => {
    assert.equal(run.status, 0, `the probe failed (exit ${run.status}):\n${run.stdout}\n${run.stderr.slice(-600)}`);
    assert.match(run.stdout, /PROBE PASSED/);
    const found = captured();
    assert.deepEqual(Object.keys(found).sort(), ['frame.jpg', 'frame.png'], `both pictures were reported:\n${run.stdout}`);
  });

  it('writes a PNG of the film’s own size, whole and not empty', () => {
    const file = path.join(shots, 'frame.png');
    assert.ok(existsSync(file), 'frame.png is where the probe said');
    const info = captured()['frame.png'];
    const b = readFileSync(file);
    assert.equal(b.length, info.bytes, 'the size on disk is the size libmpv reported');
    assert.deepEqual([...b.subarray(0, 8)], [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a], 'a PNG signature');
    assert.deepEqual({ width: b.readUInt32BE(16), height: b.readUInt32BE(20) }, SIZE, 'the size of the film, not of the picture the page asked for');
    assert.deepEqual([...b.subarray(-12)], [0, 0, 0, 0, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82], 'the file ends with its IEND chunk (it was written whole)');
    assert.deepEqual({ width: info.width, height: info.height }, SIZE, 'libmpv knows the size of the film’s picture');
    assert.deepEqual(sizeOf(file), SIZE, 'ffmpeg decodes it at that size');
    assert.ok(b.length > 20_000, `a picture with detail is more than a few bytes (${b.length})`);
  });

  it('the PNG is the frame the film stopped on', () => {
    const info = captured()['frame.png'];
    const m = whichFrame(path.join(shots, 'frame.png'), info.position);
    const offset = (m.bestTime - info.position) * FPS; // in frames
    const what = `frame ${m.best.frame} (${m.bestTime.toFixed(3)} s), the film stopped at ${info.position.toFixed(3)} s: ${m.best.brightness.toFixed(1)} dB, next best ${m.runnerUp.brightness.toFixed(1)} dB`;
    console.log(`# the PNG is ${what}`);
    // the frame at the reported time, or the one after it (libmpv's "current frame" can already be the next); nothing further off
    assert.ok(offset > -0.6 && offset < 1.6, `not the frame the film stopped on (${what})`);
    assert.ok(m.best.brightness >= 38, `not that frame of the clip (${what})`);
    assert.ok(m.best.brightness > m.runnerUp.brightness + 3, `not clearly one frame (${what})`);
  });

  it('writes a JPEG of the same picture, whole and of the same size', () => {
    const file = path.join(shots, 'frame.jpg');
    assert.ok(existsSync(file), 'frame.jpg is where the probe said');
    const info = captured()['frame.jpg'];
    const b = readFileSync(file);
    assert.equal(b.length, info.bytes);
    assert.ok(b[0] === 0xff && b[1] === 0xd8 && b[2] === 0xff, 'a JPEG start marker');
    assert.ok(b.at(-2) === 0xff && b.at(-1) === 0xd9, 'a JPEG end marker (written whole)');
    assert.deepEqual(sizeOf(file), SIZE, 'ffmpeg decodes it at the size of the film');
    const like = psnr(file, path.join(shots, 'frame.png'), BRIGHTNESS);
    console.log(`# the JPEG compared with the PNG: ${like.toFixed(1)} dB (brightness)`);
    assert.ok(like >= 30, `the JPEG is not the picture the PNG is (${like.toFixed(1)} dB)`);
    assert.ok(statSync(file).size < statSync(path.join(shots, 'frame.png')).size * 1.5, 'a JPEG is not larger than the PNG of the same picture by much');
  });
});
