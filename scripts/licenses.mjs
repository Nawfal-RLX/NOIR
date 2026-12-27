#!/usr/bin/env node
// Generates THIRD-PARTY-NOTICES.txt: the licence of every Rust crate and every npm package that
// ends up inside the Windows build, with the full licence text of each one (identical texts are
// printed once and list the packages they cover).
//
//   node scripts/licenses.mjs <output file>
//
// What counts as "ends up inside": the crates `noir` needs at run time on x86_64-pc-windows-gnu
// (normal dependencies only – no build scripts, no dev-dependencies, no other platforms) and the
// `dependencies` of package.json with everything they depend on. Dev tooling (vite, vitest,
// typescript…) is compiled away and is not distributed, so it is not listed.
//
// It needs `cargo` and the crates in the local registry (`cargo fetch` once) plus `npm ci`.
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { existsSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const out = process.argv[2];
if (!out) {
  console.error('usage: node scripts/licenses.mjs <output file>');
  process.exit(2);
}

const LICENCE_FILE = /^(licen[cs]e|copying|unlicen[cs]e|notice|copyright)([-_.].*)?$/i;

/** Every licence-looking file directly inside `dir`, as [name, text]. */
function licenceFiles(dir) {
  const found = [];
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    if (!entry.isFile() || !LICENCE_FILE.test(entry.name)) continue;
    if (/\.(rs|js|ts|json|toml|png|svg)$/i.test(entry.name)) continue;
    const text = readFileSync(join(dir, entry.name), 'utf8').replace(/\r\n/g, '\n').trim();
    if (text) found.push([entry.name, text]);
  }
  return found.sort((a, b) => a[0].localeCompare(b[0]));
}

// ── Rust ────────────────────────────────────────────────────────────────────────────────────────
const target = process.env.NOIR_LICENSE_TARGET || 'x86_64-pc-windows-gnu';
const metadata = JSON.parse(
  execFileSync(
    'cargo',
    ['metadata', '--format-version', '1', '--filter-platform', target, '--locked', '--offline'],
    { cwd: root, maxBuffer: 256 * 1024 * 1024, encoding: 'utf8' },
  ),
);
const byId = new Map(metadata.packages.map((p) => [p.id, p]));
const nodes = new Map(metadata.resolve.nodes.map((n) => [n.id, n]));
const roots = metadata.workspace_members;
const seen = new Set(roots);
const queue = [...roots];
while (queue.length) {
  const node = nodes.get(queue.pop());
  if (!node) continue;
  for (const dep of node.deps) {
    // kind === null is a normal dependency; "build" and "dev" never ship
    if (!dep.dep_kinds.some((k) => k.kind === null)) continue;
    if (seen.has(dep.pkg)) continue;
    seen.add(dep.pkg);
    queue.push(dep.pkg);
  }
}
const workspaceNames = new Set(roots.map((id) => byId.get(id).name));
const crates = [...seen]
  .map((id) => byId.get(id))
  .filter((p) => p && !workspaceNames.has(p.name))
  .sort((a, b) => a.name.localeCompare(b.name) || a.version.localeCompare(b.version));

// ── npm ─────────────────────────────────────────────────────────────────────────────────────────
const pkgJson = JSON.parse(readFileSync(join(root, 'package.json'), 'utf8'));
const npmSeen = new Map();
function visitNpm(name, from) {
  // resolve like Node does: the nearest node_modules going upwards
  let dir = from;
  let found = null;
  for (;;) {
    const candidate = join(dir, 'node_modules', name);
    if (existsSync(join(candidate, 'package.json'))) {
      found = candidate;
      break;
    }
    const parent = dirname(dir);
    if (parent === dir || !parent.startsWith(root)) break;
    dir = parent;
  }
  if (!found) return;
  const meta = JSON.parse(readFileSync(join(found, 'package.json'), 'utf8'));
  const key = `${meta.name}@${meta.version}`;
  if (npmSeen.has(key)) return;
  npmSeen.set(key, { meta, dir: found });
  for (const dep of Object.keys(meta.dependencies ?? {})) visitNpm(dep, found);
}
for (const dep of Object.keys(pkgJson.dependencies ?? {})) visitNpm(dep, root);
const npmPackages = [...npmSeen.values()].sort((a, b) => a.meta.name.localeCompare(b.meta.name));

// ── group by identical text ─────────────────────────────────────────────────────────────────────
/** @type {Map<string, {text: string, users: string[]}>} */
const texts = new Map();
const missing = [];
function addText(label, files) {
  if (files.length === 0) {
    missing.push(label);
    return;
  }
  for (const [, text] of files) {
    const hash = createHash('sha256').update(text).digest('hex');
    const entry = texts.get(hash) ?? { text, users: [] };
    if (!entry.users.includes(label)) entry.users.push(label);
    texts.set(hash, entry);
  }
}

const rustLines = [];
for (const pkg of crates) {
  const label = `${pkg.name} ${pkg.version}`;
  const dir = dirname(pkg.manifest_path);
  let files = licenceFiles(dir);
  if (files.length === 0 && pkg.license_file) {
    const p = join(dir, pkg.license_file);
    if (existsSync(p)) files = [[pkg.license_file, readFileSync(p, 'utf8').replace(/\r\n/g, '\n').trim()]];
  }
  addText(label, files);
  rustLines.push(`  ${label} — ${pkg.license ?? 'see licence text'}${pkg.repository ? ` — ${pkg.repository}` : ''}`);
}
const npmLines = [];
for (const { meta, dir } of npmPackages) {
  const label = `${meta.name} ${meta.version}`;
  addText(label, licenceFiles(dir));
  const licence = typeof meta.license === 'string' ? meta.license : (meta.license?.type ?? 'see licence text');
  const repo = typeof meta.repository === 'string' ? meta.repository : (meta.repository?.url ?? '');
  npmLines.push(`  ${label} — ${licence}${repo ? ` — ${repo}` : ''}`);
}

// Crates whose licence is an SPDX expression with no file in the package (some small crates rely on
// the expression alone). Their standard texts are covered by the others; we say so rather than hide it.
const header = `NOIR — third-party notices
==========================

NOIR is released under the MIT licence (licenses/NOIR-LICENSE.txt). It is built from the software
listed below. Each package keeps its own licence; the full text of every licence follows the lists.
This file is generated by scripts/licenses.mjs from Cargo.lock and package-lock.json, so it always
matches what was built.

The video library libmpv (libmpv-2.dll) is a separate work: see licenses/libmpv-NOTICE.txt.

Rust crates compiled into noir.exe (${crates.length})
${'-'.repeat(46)}
${rustLines.join('\n')}

npm packages bundled into the interface (${npmPackages.length})
${'-'.repeat(46)}
${npmLines.join('\n')}
`;

const body = [...texts.values()]
  .sort((a, b) => b.users.length - a.users.length || a.text.localeCompare(b.text))
  .map(({ text, users }) => {
    const list = users.length > 12 ? `${users.slice(0, 12).join(', ')} and ${users.length - 12} more` : users.join(', ');
    return `\n${'='.repeat(78)}\nApplies to: ${list}\n${'='.repeat(78)}\n\n${text}\n`;
  })
  .join('');

const footer = missing.length
  ? `\n${'='.repeat(78)}\nPackages that name their licence in their metadata but ship no licence file of their own:\n${missing.join(', ')}\nTheir licences are the SPDX identifiers shown in the lists above; the texts of the common ones appear in this file.\n`
  : '';

writeFileSync(out, `${header}${body}${footer}`);
console.log(
  `wrote ${out}: ${crates.length} crates, ${npmPackages.length} npm packages, ${texts.size} distinct licence texts` +
    (missing.length ? `, ${missing.length} without a licence file` : ''),
);
