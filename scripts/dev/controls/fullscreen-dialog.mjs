// Builds scripts/dev/controls/fullscreen-dialog.c, runs it under Xvfb + i3 (with i3's own verbose log) and reports, over
// time, whether the window is full screen, whether the Save dialog is visible and where the keyboard focus is.
//
//   node scripts/dev/controls/fullscreen-dialog.mjs [parented|unparented|nonmodal] [smart|leave_fullscreen|ignore] [present|nopresent]
//
// The second argument is i3's `popup_during_fullscreen` setting. Needs gcc, the GTK 3 development files (pkg-config
// gtk+-3.0), Xvfb, i3, xdotool and xprop. Everything it makes is in a temporary folder.
import { spawn, spawnSync } from 'node:child_process';
import { mkdtempSync, writeFileSync, readFileSync, openSync, closeSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { startDisplay, sleep, run, removeQuietly } from '../real-window.mjs';

const here = path.dirname(fileURLToPath(import.meta.url));
const [mode = 'parented', popup = 'smart', present = 'present'] = process.argv.slice(2);
const dir = mkdtempSync(path.join(tmpdir(), 'noir-ctl-'));

const flags = spawnSync('pkg-config', ['--cflags', '--libs', 'gtk+-3.0'], { encoding: 'utf8' });
if (flags.status !== 0) throw new Error(`pkg-config could not find GTK 3: ${flags.stderr}`);
const binary = path.join(dir, 'fullscreen-dialog');
const cc = spawnSync('gcc', ['-o', binary, path.join(here, 'fullscreen-dialog.c'), ...flags.stdout.trim().split(/\s+/)], { encoding: 'utf8' });
if (cc.status !== 0) throw new Error(`gcc failed: ${cc.stderr}`);

const display = await startDisplay({ wm: false });
const cfg = path.join(dir, 'i3.config');
writeFileSync(cfg, `font pango:monospace 8\ndefault_border none\ndefault_floating_border none\nhide_edge_borders both\nfocus_follows_mouse no\npopup_during_fullscreen ${popup}\n`);
const logPath = path.join(dir, 'i3.log');
const fd = openSync(logPath, 'w');
const i3 = spawn('i3', ['-V', '-d', 'all', '-c', cfg], { env: { ...process.env, DISPLAY: display.display, HOME: dir }, stdio: ['ignore', fd, fd] });
await sleep(1500);
const env = { ...process.env, DISPLAY: display.display, HOME: dir, NO_AT_BRIDGE: '1', GTK_A11Y: 'none' };
const t0 = Date.now();
let out = '';
const ctl = spawn(binary, [mode, present], { env, stdio: ['ignore', 'pipe', 'pipe'] });
ctl.stdout.on('data', (d) => {
  for (const l of String(d).split('\n').filter(Boolean)) out += `${String(Date.now() - t0).padStart(5)}ms  ctl: ${l}\n`;
});
ctl.stderr.on('data', () => {});
const timeline = [];
let last = '';
const end = Date.now() + 8500;
while (Date.now() < end) {
  const id = run('xdotool', ['search', '--onlyvisible', '--name', '^CTL$'], display.env).out.split('\n').filter(Boolean).pop();
  const state = id ? run('xprop', ['-id', id, '_NET_WM_STATE'], display.env).out.replace('_NET_WM_STATE(ATOM) = ', '') : '(no window)';
  const dlg = run('xdotool', ['search', '--onlyvisible', '--name', 'Save Screenshot'], display.env).out.split('\n').filter(Boolean).pop();
  const focus = run('xdotool', ['getwindowfocus', 'getwindowname'], display.env).out || '(none)';
  const line = `ctl window: [${state}]   dialog visible: ${dlg ? 'yes' : 'no'}   keyboard focus: ${focus}`;
  if (line !== last) {
    timeline.push(`${String(Date.now() - t0).padStart(5)}ms  ${line}`);
    last = line;
  }
  await sleep(40);
}
console.log(`--- mode=${mode} popup_during_fullscreen=${popup} ${present}`);
console.log(timeline.join('\n'));
console.log(out.trim());
for (const p of [ctl, i3]) {
  try {
    p.kill('SIGTERM');
  } catch {
    /* gone */
  }
}
await sleep(400);
closeSync(fd);
const log = readFileSync(logPath, 'utf8')
  .split('\n')
  .filter((l) => /fullscreen|popup|transient|Leaving|floating|manage/i.test(l) && !/con_border_style/.test(l));
console.log('--- i3 log lines about fullscreen/popup/transient (the last 40):');
console.log(log.slice(-40).join('\n'));
await display.stop();
removeQuietly(dir);
