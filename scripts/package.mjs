#!/usr/bin/env node
// node scripts/package.mjs [--out ../NOIR-Desktop.tar.gz]
// Packs the source tree into NOIR-Desktop.tar.gz, leaving out build output, caches,
// dependencies, demo data and anything that could hold a secret, then verifies the
// archive (gzip integrity, no forbidden paths, no credential-looking strings, checksum).
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { mkdtempSync, readFileSync, readdirSync, statSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const argOut = process.argv.indexOf('--out');
const out = path.resolve(argOut > 0 ? process.argv[argOut + 1] : path.join(root, '..', 'NOIR-Desktop.tar.gz'));
const top = 'NOIR-Desktop';

const EXCLUDES = [
  'target', 'target-win', 'node_modules', 'dist', '.demo', '.env', '.git', 'gen', 'test-results', 'playwright-report', 'coverage',
  '*.db', '*.db-shm', '*.db-wal', '*.sqlite', '*.log', '*.tsbuildinfo', '.DS_Store', 'Thumbs.db', '*.whl', '*.exe', '*.dll',
  'vendor/windows/PROVENANCE.txt',
];
const run = (cmd, args, opts = {}) => {
  const r = spawnSync(cmd, args, { encoding: 'utf8', maxBuffer: 1 << 28, ...opts });
  if (r.status !== 0) throw new Error(`${cmd} ${args.join(' ')} failed:\n${r.stderr}`);
  return r.stdout;
};

console.log(`packing ${root}\n     -> ${out}`);
const excludeArgs = EXCLUDES.flatMap((e) => ['--exclude', e]);
run('tar', [...excludeArgs, '--transform', `s,^\\.,${top},`, '-czf', out, '-C', root, '.']);

// --- verify --------------------------------------------------------------------------
run('gzip', ['-t', out]);
const listing = run('tar', ['-tzf', out]).split('\n').filter(Boolean);
const forbidden = listing.filter((p) => /(^|\/)(target|target-win|node_modules|\.demo|\.git)(\/|$)|(^|\/)\.env$|(^|\/)PROVENANCE\.txt$|\.(db|sqlite|log|whl|exe|dll)$/.test(p));
if (forbidden.length) throw new Error(`forbidden paths in the archive:\n${forbidden.slice(0, 10).join('\n')}`);
for (const need of ['README.md', 'LICENSE', '.env.example', '.gitignore', 'package.json', 'Cargo.toml', 'src-tauri/tauri.conf.json', 'crates/noir-core/Cargo.toml', 'src/main.tsx', 'vendor/windows/libmpv.lock.json']) {
  if (!listing.includes(`${top}/${need}`)) throw new Error(`missing from the archive: ${need}`);
}

const scratch = mkdtempSync(path.join(tmpdir(), 'noir-verify-'));
run('tar', ['-xzf', out, '-C', scratch]);
const walk = (dir) =>
  readdirSync(dir, { withFileTypes: true }).flatMap((d) => (d.isDirectory() ? walk(path.join(dir, d.name)) : [path.join(dir, d.name)]));
const files = walk(scratch);
const suspicious = [];
const patterns = [/eyJ[A-Za-z0-9_-]{20,}\.[A-Za-z0-9_-]{20,}\.[A-Za-z0-9_-]{10,}/, /\b[0-9a-f]{32}\b(?=['"]\s*[,;)\n])/];
for (const f of files) {
  if (statSync(f).size > 2_000_000 || /\.(png|woff2?|ico|icns|lock|mkv|mp4)$/.test(f)) continue;
  const text = readFileSync(f, 'utf8');
  for (const p of patterns) if (p.test(text) && !/Cargo\.lock|package-lock/.test(f)) suspicious.push(`${path.relative(scratch, f)} matches ${p}`);
}
if (suspicious.length) console.warn(`review these (possible credentials):\n${suspicious.join('\n')}`);

const sum = createHash('sha256').update(readFileSync(out)).digest('hex');
writeFileSync(`${out}.sha256`, `${sum}  ${path.basename(out)}\n`);
console.log(`ok: ${listing.length} entries, ${(statSync(out).size / 1048576).toFixed(2)} MiB, sha256 ${sum}`);
