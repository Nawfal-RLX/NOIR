// Builds a demo media library on disk: real, tiny, playable video files (made with
// ffmpeg) laid out the way NOIR expects, from the fictional catalog.
import { spawnSync } from 'node:child_process';
import { copyFileSync, existsSync, mkdirSync, readFileSync, rmSync, writeFileSync, utimesSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import path from 'node:path';

const here = path.dirname(fileURLToPath(import.meta.url));
export const catalog = JSON.parse(readFileSync(path.join(here, '..', '..', 'tests', 'fixtures', 'catalog.json'), 'utf8'));

const SRT = `1
00:00:01,000 --> 00:00:05,000
This is the first subtitle line.

2
00:00:06,000 --> 00:00:10,000
And this is the second one.

3
00:00:11,000 --> 00:00:16,000
Subtitles come from the file itself.
`;

function ffmpeg(args) {
  const r = spawnSync('ffmpeg', ['-hide_banner', '-loglevel', 'error', '-y', ...args], { encoding: 'utf8' });
  if (r.status !== 0) throw new Error(`ffmpeg failed: ${r.stderr || r.error}`);
}

/**
 * Makes the base clips once (`mkv` with two audio tracks and subtitles, `mp4` plain).
 * Every video in the library is a copy of one of them.
 */
export function ensureClips(dir, seconds = 20) {
  mkdirSync(dir, { recursive: true });
  const mkv = path.join(dir, 'clip.mkv');
  const mp4 = path.join(dir, 'clip.mp4');
  const srt = path.join(dir, 'clip.srt');
  if (existsSync(mkv) && existsSync(mp4)) return { mkv, mp4 };
  writeFileSync(srt, SRT);
  const video = ['-f', 'lavfi', '-i', `testsrc2=size=320x180:rate=24:duration=${seconds}`];
  const tone = (hz) => ['-f', 'lavfi', '-i', `sine=frequency=${hz}:duration=${seconds}`];
  ffmpeg([
    ...video, ...tone(440), ...tone(660), '-i', srt,
    '-map', '0:v', '-map', '1:a', '-map', '2:a', '-map', '3:s',
    '-c:v', 'libx264', '-preset', 'ultrafast', '-crf', '38', '-pix_fmt', 'yuv420p', '-g', '24',
    '-c:a', 'aac', '-b:a', '48k', '-c:s', 'srt',
    '-metadata:s:a:0', 'language=eng', '-metadata:s:a:1', 'language=jpn', '-metadata:s:s:0', 'language=eng',
    mkv,
  ]);
  ffmpeg([...video, ...tone(440), '-map', '0:v', '-map', '1:a', '-c:v', 'libx264', '-preset', 'ultrafast', '-crf', '38', '-pix_fmt', 'yuv420p', '-c:a', 'aac', '-b:a', '48k', '-shortest', mp4]);
  return { mkv, mp4 };
}

/** Writes one video file (a copy of the base clip) and returns its path. */
export function writeVideo(clips, target, ageMinutes = 30) {
  mkdirSync(path.dirname(target), { recursive: true });
  copyFileSync(path.extname(target).toLowerCase() === '.mp4' ? clips.mp4 : clips.mkv, target);
  // old enough that the watcher's "still being written" check never delays it
  const t = new Date(Date.now() - ageMinutes * 60_000);
  utimesSync(target, t, t);
  return target;
}

/** Lays out the whole demo library below `root`. */
export function createLibrary(root, clips, { only } = {}) {
  let files = 0;
  for (const entry of catalog.library) {
    if (only && !only.includes(entry.folder)) continue;
    for (const rel of entry.files) {
      writeVideo(clips, path.join(root, entry.folder, rel));
      files++;
    }
  }
  return files;
}

export function removeTree(dir) {
  rmSync(dir, { recursive: true, force: true });
}
