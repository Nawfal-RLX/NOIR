#!/usr/bin/env node
// A smoke test of NOIR-Setup-x64.exe and NOIR-Portable-x64.zip on a Windows computer: what a person does with an
// installer, done by a script. It is made for GitHub's Windows runners (see .github/workflows/windows-release.yml) but
// runs on any Windows 10/11 x86-64 PC with Node.js 18 or newer, in a PowerShell or cmd window:
//
//   node scripts\windows\installer-smoke.mjs --installer NOIR-Setup-x64.exe --portable NOIR-Portable-x64.zip --out smoke-out
//
// WARNING: it installs NOIR for the current user (into %LOCALAPPDATA%\NOIR, like a person clicking through) and then
// uninstalls it again, and it deletes the NOIR data of the current user (%APPDATA%\noir, %LOCALAPPDATA%\noir and the
// WebView2 profile %LOCALAPPDATA%\app.noir.desktop) at the start and at the end, because the test has to begin on a
// computer that never had NOIR. Do not run it on a computer whose NOIR library you want to keep. It refuses to run
// unless NOIR_SMOKE_I_UNDERSTAND=1 is set (the workflow sets it).
//
// STATUS: this script has NEVER been run: not on Windows, not under Wine, not on GitHub. All that was done with it is
// `node --check` (the syntax is valid) and reading it through. The same checks, written for bash, are what
// scripts/windows/installer-test.sh runs under Wine (61 checks, passed on the shipped installer), so the idea is tested,
// but this file is not. Expect to fix small things the first time it meets real Windows, and read its first report as a
// test of the script as much as of the installer.
//
// The checks, in order:
//   1. a silent install (/S) exits 0 and puts every file where it belongs; libmpv-2.dll is the locked build;
//      "Apps & features" and the Start menu entry exist; nothing goes to Program Files
//   2. (informational, not counted) the installed program is started for 25 seconds with a data folder of its own: does it
//      stay up, and where does its log say it keeps its data. It needs the WebView2 runtime, which the installer sets up
//      when it is missing, so a runner without a desktop or without network may legitimately fail here
//   3. a second install over the first repairs damaged files and leaves the user's data alone
//   4. uninstall.exe /S removes the program, the Start menu entry and the registry key and keeps the user's data
//   5. a fresh install, then uninstall.exe /S /DELETEAPPDATA removes the user's data as well
//   6. the portable zip holds what it says; (informational) the program started from it keeps its data beside itself
//
// Exit code: 0 when every counted check passed, 1 when one failed, 2 when the test could not start.
import { spawn, spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { appendFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { inflateRawSync } from 'node:zlib';

const here = dirname(fileURLToPath(import.meta.url));
const root = resolve(here, '..', '..');
const argv = process.argv.slice(2);
const opt = (name, fallback = '') => {
  const i = argv.indexOf(name);
  return i >= 0 && argv[i + 1] ? argv[i + 1] : fallback;
};

if (process.platform !== 'win32') {
  console.error('installer-smoke: this script is for Windows (it runs the installer for real).');
  process.exit(2);
}
if (process.env.NOIR_SMOKE_I_UNDERSTAND !== '1') {
  console.error('installer-smoke: it installs and uninstalls NOIR for the current user and deletes the current user\'s NOIR data.\n' +
    'Set NOIR_SMOKE_I_UNDERSTAND=1 to say that is all right on this computer.');
  process.exit(2);
}
if (!opt('--installer')) {
  console.error('usage: node scripts\\windows\\installer-smoke.mjs --installer <NOIR-Setup-x64.exe> [--portable <NOIR-Portable-x64.zip>] [--out <folder>]');
  process.exit(2);
}
const installer = resolve(opt('--installer'));
const portableZip = opt('--portable') ? resolve(opt('--portable')) : '';
const outDir = resolve(opt('--out', 'smoke-out'));
for (const f of [installer, portableZip].filter(Boolean)) {
  if (!existsSync(f)) {
    console.error(`installer-smoke: ${f} does not exist`);
    process.exit(2);
  }
}
mkdirSync(outDir, { recursive: true });

const lock = JSON.parse(readFileSync(join(root, 'vendor', 'windows', 'libmpv.lock.json'), 'utf8'));
const appdata = process.env.APPDATA;
const localappdata = process.env.LOCALAPPDATA;
if (!appdata || !localappdata) {
  console.error('installer-smoke: %APPDATA% and %LOCALAPPDATA% are not set');
  process.exit(2);
}
const inst = join(localappdata, 'NOIR');
const startMenuLink = join(appdata, 'Microsoft', 'Windows', 'Start Menu', 'Programs', 'NOIR.lnk');
const uninstKey = 'HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\NOIR';
const libraryData = join(appdata, 'noir');
const cacheData = join(localappdata, 'noir');
const webviewData = join(localappdata, 'app.noir.desktop');

// ── small helpers ────────────────────────────────────────────────────────────────────────────────
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const logLines = [];
let pass = 0;
let fail = 0;
const note = (line) => {
  console.log(line);
  logLines.push(line);
};
const ok = (what) => {
  pass++;
  note(`  ok    ${what}`);
};
const bad = (what, why = '') => {
  fail++;
  note(`  FAIL  ${what}${why ? `  (${why})` : ''}`);
};
const info = (line) => note(`  info  ${line}`);
const check = (what, condition, why = '') => (condition ? ok(what) : bad(what, why));

const sha256 = (file) => createHash('sha256').update(readFileSync(file)).digest('hex');
const nonEmpty = (file) => existsSync(file) && statSync(file).size > 0;
const run = (file, args, options = {}) => {
  const r = spawnSync(file, args, { encoding: 'utf8', windowsHide: true, timeout: 600_000, ...options });
  return { status: r.status, out: `${r.stdout ?? ''}${r.stderr ?? ''}`, error: r.error };
};
const until = async (condition, ms = 120_000, step = 500) => {
  const end = Date.now() + ms;
  while (Date.now() < end) {
    if (condition()) return true;
    await sleep(step);
  }
  return condition();
};
const wipe = (dir) => rmSync(dir, { recursive: true, force: true, maxRetries: 5, retryDelay: 400 });
const wipeUserData = () => [libraryData, cacheData, webviewData].forEach(wipe);

function regValue(name) {
  const r = run('reg', ['query', uninstKey, '/v', name]);
  if (r.status !== 0) return null;
  for (const line of r.out.split(/\r?\n/)) {
    const m = line.match(/^\s+(\S+)\s+REG_\w+\s+(.*)$/);
    if (m && m[1] === name) return m[2].trim();
  }
  return null;
}
const regHasKey = () => run('reg', ['query', uninstKey]).status === 0;

/** The NSIS uninstaller copies itself away and starts the copy (Au_.exe) and returns at once; the copy does the work. */
function uninstallerRunning() {
  const r = run('tasklist', ['/FI', 'IMAGENAME eq Au_.exe', '/FO', 'CSV', '/NH']);
  return r.status === 0 && /"Au_\.exe"/i.test(r.out);
}
async function uninstall(extra = []) {
  const r = run(join(inst, 'uninstall.exe'), ['/S', ...extra]);
  // the work is done when the copy has ended (and the program folder and registry key are gone); look for it for a while
  await sleep(1500);
  await until(() => !uninstallerRunning(), 180_000, 700);
  await until(() => !existsSync(inst) && !regHasKey(), 60_000, 500);
  await sleep(2000);
  return r;
}

/** Reads a plain deflate zip (what make-portable.py writes) into a folder. */
function unzip(zipFile, dest) {
  const buf = readFileSync(zipFile);
  const eocd = buf.lastIndexOf(Buffer.from([0x50, 0x4b, 0x05, 0x06]));
  if (eocd < 0) throw new Error('not a zip file');
  const count = buf.readUInt16LE(eocd + 10);
  let p = buf.readUInt32LE(eocd + 16);
  const base = resolve(dest);
  for (let i = 0; i < count; i++) {
    if (buf.readUInt32LE(p) !== 0x02014b50) throw new Error('damaged zip directory');
    const method = buf.readUInt16LE(p + 10);
    const size = buf.readUInt32LE(p + 20);
    const nameLength = buf.readUInt16LE(p + 28);
    const extraLength = buf.readUInt16LE(p + 30);
    const commentLength = buf.readUInt16LE(p + 32);
    const localAt = buf.readUInt32LE(p + 42);
    const name = buf.toString('utf8', p + 46, p + 46 + nameLength);
    p += 46 + nameLength + extraLength + commentLength;
    const target = resolve(base, ...name.split('/'));
    if (target !== base && !target.startsWith(base + '\\')) throw new Error(`unsafe path in the zip: ${name}`);
    if (name.endsWith('/')) {
      mkdirSync(target, { recursive: true });
      continue;
    }
    const dataAt = localAt + 30 + buf.readUInt16LE(localAt + 26) + buf.readUInt16LE(localAt + 28);
    const data = buf.subarray(dataAt, dataAt + size);
    mkdirSync(dirname(target), { recursive: true });
    writeFileSync(target, method === 0 ? data : inflateRawSync(data));
  }
}

/** Starts a program for a while; says whether it was still running at the end, and stops it. */
async function runFor(exe, seconds, env = {}, cwd) {
  const child = spawn(exe, [], { cwd, env: { ...process.env, ...env }, stdio: 'ignore', windowsHide: false });
  let ended = null;
  child.on('exit', (code, signal) => {
    ended = { code, signal };
  });
  child.on('error', (e) => {
    ended = { error: e.message };
  });
  await sleep(seconds * 1000);
  const stillRunning = ended === null;
  if (stillRunning) run('taskkill', ['/PID', String(child.pid), '/T', '/F']);
  await sleep(1500);
  return { stillRunning, ended };
}
const readLogs = (dir) => {
  try {
    return readdirSync(dir).map((f) => readFileSync(join(dir, f), 'utf8')).join('\n');
  } catch {
    return '';
  }
};

const finish = () => {
  note('');
  note(`installer smoke test: ${pass} passed, ${fail} failed`);
  writeFileSync(join(outDir, 'smoke.txt'), `${logLines.join('\n')}\n`);
  if (process.env.GITHUB_STEP_SUMMARY) {
    const summary = ['### NOIR installer smoke test on Windows', '', `${pass} passed, ${fail} failed`, '', '```', ...logLines, '```', ''];
    appendFileSync(process.env.GITHUB_STEP_SUMMARY, summary.join('\n'));
  }
  process.exit(fail === 0 ? 0 : 1);
};

// ── start from a computer that never had NOIR ───────────────────────────────────────────────────────
note(`== a clean start (Windows ${process.env.OS ?? ''}, ${process.arch}, Node ${process.version})`);
if (existsSync(join(inst, 'uninstall.exe'))) await uninstall(['/DELETEAPPDATA']);
wipe(inst);
wipeUserData();
check('NOIR is not installed to begin with', !existsSync(inst) && !regHasKey());

// ── 1. silent install ──────────────────────────────────────────────────────────────────────────
note('');
note('== 1. silent install (NOIR-Setup-x64.exe /S)');
const first = run(installer, ['/S']);
check('the installer exits 0', first.status === 0, `exit ${first.status}${first.error ? `, ${first.error.message}` : ''}`);
const wanted = [
  'noir.exe', 'libmpv-2.dll', 'WebView2Loader.dll', 'fallback/vulkan-1.dll', 'README-WINDOWS.txt', 'uninstall.exe',
  'guide/index.html', 'installer/header.png', 'licenses/NOIR-LICENSE.txt', 'licenses/LGPL-2.1.txt',
  'licenses/libmpv-NOTICE.txt', 'licenses/THIRD-PARTY-NOTICES.txt',
];
for (const f of wanted) check(`installed: ${f}`, nonEmpty(join(inst, ...f.split('/'))));
check('the installed guide is the real page (the finish page links to it)',
  nonEmpty(join(inst, 'guide', 'index.html')) && readFileSync(join(inst, 'guide', 'index.html'), 'utf8').includes('The NOIR guide'));
check('libmpv-2.dll is byte-identical to the locked build', nonEmpty(join(inst, 'libmpv-2.dll')) && sha256(join(inst, 'libmpv-2.dll')) === lock.dllSha256);
check('Apps & features: DisplayName = NOIR', regValue('DisplayName') === 'NOIR', String(regValue('DisplayName')));
check('Apps & features: DisplayVersion = 1.0.0', regValue('DisplayVersion') === '1.0.0', String(regValue('DisplayVersion')));
check('Apps & features: Publisher = NOIR', regValue('Publisher') === 'NOIR', String(regValue('Publisher')));
check('Apps & features: UninstallString points into the install folder',
  /AppData\\Local\\NOIR\\uninstall\.exe/i.test(regValue('UninstallString') ?? ''), String(regValue('UninstallString')));
check('Start menu shortcut NOIR.lnk', existsSync(startMenuLink));
const programFiles = process.env.ProgramFiles ?? 'C:\\Program Files';
check('no Program Files install (per-user)', !existsSync(join(programFiles, 'NOIR')));

// ── 2. the installed program starts (informational) ─────────────────────────────────────────────────
note('');
note('== 2. the installed program (informational: it needs WebView2 and a desktop)');
{
  const data = mkdtempSync(join(tmpdir(), 'noir-smoke-data-'));
  const r = await runFor(join(inst, 'noir.exe'), 25, { NOIR_DATA_DIR: data });
  const logs = readLogs(join(data, 'logs')) || readLogs(join(data, 'data', 'logs'));
  info(r.stillRunning ? 'noir.exe was still running after 25 seconds' : `noir.exe ended by itself: ${JSON.stringify(r.ended)}`);
  info(`its log ${/where NOIR keeps its data/.test(logs) ? 'says where it keeps its data' : 'has no such line (or there is no log)'}; ${/NOIR window ready/.test(logs) ? 'and it says "NOIR window ready"' : 'no "NOIR window ready" line'}`);
  const lines = logs.split(/\r?\n/).filter((l) => /WARN|ERROR/.test(l)).slice(0, 8);
  for (const l of lines) info(`log: ${l.slice(0, 200)}`);
  wipe(data);
}

// ── 3. an install over an install ─────────────────────────────────────────────────────────────────
note('');
note('== 3. user data survives an upgrade; damaged files are repaired');
mkdirSync(libraryData, { recursive: true });
mkdirSync(join(cacheData, 'cache', 'artwork'), { recursive: true });
writeFileSync(join(libraryData, 'noir.db'), 'my library');
writeFileSync(join(cacheData, 'cache', 'artwork', 'poster.jpg'), 'poster');
writeFileSync(join(inst, 'libmpv-2.dll'), 'tampered');
rmSync(join(inst, 'README-WINDOWS.txt'), { force: true });
const second = run(installer, ['/S']);
check('a second install over the first exits 0', second.status === 0, `exit ${second.status}`);
check('the damaged libmpv-2.dll was replaced', nonEmpty(join(inst, 'libmpv-2.dll')) && sha256(join(inst, 'libmpv-2.dll')) === lock.dllSha256);
check('the missing README-WINDOWS.txt was put back', nonEmpty(join(inst, 'README-WINDOWS.txt')));
check('the library database is untouched', existsSync(join(libraryData, 'noir.db')) && readFileSync(join(libraryData, 'noir.db'), 'utf8') === 'my library');
check('the artwork cache is untouched', existsSync(join(cacheData, 'cache', 'artwork', 'poster.jpg')));
check('only one Apps & features entry (the second install replaced the first)', regValue('DisplayName') === 'NOIR');

// ── 4. uninstall keeps the user's data ──────────────────────────────────────────────────────────────
note('');
note('== 4. uninstall.exe /S');
const gone = await uninstall();
check('the uninstaller started', gone.status === 0 || gone.status === null, `exit ${gone.status}${gone.error ? `, ${gone.error.message}` : ''}`);
check('the program folder is gone', !existsSync(inst));
check('the Start menu shortcut is gone', !existsSync(startMenuLink));
check('the Apps & features entry is gone', !regHasKey());
check('the library database was kept', existsSync(join(libraryData, 'noir.db')));
check('the artwork cache was kept', existsSync(join(cacheData, 'cache', 'artwork', 'poster.jpg')));

// ── 5. uninstall that also deletes the data ─────────────────────────────────────────────────────────
note('');
note('== 5. a fresh install, then uninstall.exe /S /DELETEAPPDATA');
mkdirSync(join(webviewData, 'EBWebView'), { recursive: true });
writeFileSync(join(webviewData, 'EBWebView', 'marker'), 'x');
const third = run(installer, ['/S']);
check('a fresh install after an uninstall exits 0', third.status === 0, `exit ${third.status}`);
check('the library database is still there before the uninstall', existsSync(join(libraryData, 'noir.db')));
await uninstall(['/DELETEAPPDATA']);
check('the program folder is gone', !existsSync(inst));
check('the library folder (%APPDATA%\\noir) was removed', !existsSync(libraryData));
check('the artwork cache (%LOCALAPPDATA%\\noir) was removed', !existsSync(cacheData));
check('the WebView2 profile was removed', !existsSync(webviewData));

// ── 6. the portable zip ───────────────────────────────────────────────────────────────────────────
if (portableZip) {
  note('');
  note('== 6. the portable zip');
  const work = mkdtempSync(join(tmpdir(), 'noir-smoke-portable-'));
  try {
    unzip(portableZip, work);
    const p = join(work, 'NOIR-Portable-x64');
    check('the zip has one top folder, NOIR-Portable-x64/', existsSync(p) && readdirSync(work).length === 1);
    for (const f of ['NOIR.exe', 'WebView2Loader.dll', 'libmpv-2.dll', 'fallback/vulkan-1.dll', 'noir-portable.txt', 'README-WINDOWS.txt',
      'guide/index.html', 'licenses/NOIR-LICENSE.txt', 'licenses/LGPL-2.1.txt', 'licenses/libmpv-NOTICE.txt', 'licenses/THIRD-PARTY-NOTICES.txt']) {
      check(`the zip has ${f}`, nonEmpty(join(p, ...f.split('/'))));
    }
    check('the zip\'s libmpv-2.dll matches the locked build', nonEmpty(join(p, 'libmpv-2.dll')) && sha256(join(p, 'libmpv-2.dll')) === lock.dllSha256);
    wipeUserData();
    const r = await runFor(join(p, 'NOIR.exe'), 25, {}, p);
    info(r.stillRunning ? 'NOIR.exe from the zip was still running after 25 seconds' : `NOIR.exe from the zip ended by itself: ${JSON.stringify(r.ended)}`);
    check('the portable run created NOIR-Data\\data\\noir.db beside the program', nonEmpty(join(p, 'NOIR-Data', 'data', 'noir.db')));
    const logs = readLogs(join(p, 'NOIR-Data', 'data', 'logs'));
    check('the portable run wrote its log beside the program', logs.length > 0);
    check('the log says it runs in portable mode', /where NOIR keeps its data[^\n]*portable mode/.test(logs));
    check('the portable run wrote nothing to %APPDATA%\\noir', !existsSync(libraryData));
    check('the portable run wrote nothing to %LOCALAPPDATA%\\noir', !existsSync(cacheData));
  } catch (e) {
    bad('the portable zip could be checked', e.message);
  } finally {
    wipe(work);
  }
}

wipeUserData();
finish();
