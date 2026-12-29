#!/usr/bin/env node
// Fetches the Windows libmpv that NOIR ships into vendor/windows/, and checks it against
// vendor/windows/libmpv.lock.json. Nothing is trusted: the archive's SHA-256 is checked before it is
// opened and the DLL's after, and a mismatch deletes what was downloaded and stops.
//
//   node scripts/windows/fetch-libmpv.mjs            download (if needed) and verify
//   node scripts/windows/fetch-libmpv.mjs --check    only verify what is already in vendor/windows (no network)
//   node scripts/windows/fetch-libmpv.mjs --from <archive.7z>   use a copy you downloaded yourself
//
// The download uses curl (Linux, macOS and Windows 10+ have it) so that proxy settings just work, and the
// extraction uses 7-Zip (7zz / 7z / 7za) or bsdtar, whichever is installed.
import { createHash } from 'node:crypto';
import { execFileSync, spawnSync } from 'node:child_process';
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..', '..');
const vendor = join(root, 'vendor', 'windows');
const lock = JSON.parse(readFileSync(join(vendor, 'libmpv.lock.json'), 'utf8'));
const dllPath = join(vendor, lock.library);

const args = process.argv.slice(2);
const checkOnly = args.includes('--check');
const fromIdx = args.indexOf('--from');
const fromArchive = fromIdx >= 0 ? resolve(args[fromIdx + 1] ?? '') : null;

function sha256(path) {
  return createHash('sha256').update(readFileSync(path)).digest('hex');
}
function fail(message) {
  console.error(`fetch-libmpv: ${message}`);
  process.exit(1);
}
function have(cmd, probe = ['--help']) {
  const r = spawnSync(cmd, probe, { stdio: 'ignore' });
  return !r.error;
}

function verifyDll() {
  if (!existsSync(dllPath)) return false;
  return statSync(dllPath).size === lock.dllBytes && sha256(dllPath) === lock.dllSha256;
}

if (verifyDll()) {
  console.log(`fetch-libmpv: ${lock.library} is in place and matches the lock (sha256 ${lock.dllSha256.slice(0, 16)}…)`);
  process.exit(0);
}
if (checkOnly) fail(`${dllPath} is missing or does not match vendor/windows/libmpv.lock.json`);

const work = mkdtempSync(join(tmpdir(), 'noir-libmpv-'));
try {
  let archive = fromArchive;
  if (!archive) {
    archive = join(work, lock.asset);
    console.log(`fetch-libmpv: downloading ${lock.url}`);
    if (!have('curl', ['--version'])) fail('curl is needed to download (or pass --from <archive.7z>)');
    execFileSync('curl', ['-fL', '--retry', '3', '--connect-timeout', '30', '-o', archive, lock.url], { stdio: 'inherit' });
  }
  const got = sha256(archive);
  if (got !== lock.archiveSha256) {
    fail(`the archive's SHA-256 is ${got}, the lock expects ${lock.archiveSha256}. Refusing to use it.`);
  }
  console.log('fetch-libmpv: archive checksum matches the lock');

  const out = join(work, 'x');
  mkdirSync(out);
  const sevenZip = ['7zz', '7z', '7za'].find((c) => have(c, ['i']));
  if (sevenZip) execFileSync(sevenZip, ['x', '-y', `-o${out}`, archive], { stdio: 'ignore' });
  else if (have('bsdtar', ['--version'])) execFileSync('bsdtar', ['-xf', archive, '-C', out], { stdio: 'ignore' });
  else if (have('tar', ['--version'])) execFileSync('tar', ['-xf', archive, '-C', out], { stdio: 'ignore' });
  else fail('no 7-Zip (7zz/7z/7za) or bsdtar found to open the .7z archive');

  const extracted = join(out, lock.library);
  if (!existsSync(extracted)) fail(`${lock.library} is not in the archive`);
  if (sha256(extracted) !== lock.dllSha256) fail(`the ${lock.library} inside the archive does not match the lock. Refusing to use it.`);

  mkdirSync(vendor, { recursive: true });
  copyFileSync(extracted, dllPath);
  writeFileSync(
    join(vendor, 'PROVENANCE.txt'),
    [
      `${lock.library} — third-party build of libmpv`,
      `Published by : ${lock.publisher}`,
      `Release      : ${lock.release}`,
      `Asset        : ${lock.asset}`,
      `URL          : ${lock.url}`,
      `Archive SHA-256 : ${lock.archiveSha256}`,
      `DLL SHA-256     : ${lock.dllSha256}`,
      `Fetched      : ${new Date().toISOString()}`,
      '',
    ].join('\n'),
  );
  console.log(`fetch-libmpv: ${lock.library} (${(lock.dllBytes / 1048576).toFixed(1)} MiB) written to vendor/windows and verified`);
} finally {
  rmSync(work, { recursive: true, force: true });
}
