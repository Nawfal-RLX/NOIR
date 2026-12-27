#!/usr/bin/env node
// node scripts/make-demo-library.mjs [--out .demo/library] [--clean]
// Creates the demo library (fictional titles, tiny real videos) for trying NOIR out.
import path from 'node:path';
import { createLibrary, ensureClips, removeTree } from './lib/demo-library.mjs';

const args = process.argv.slice(2);
const flag = (name) => args.includes(name);
const value = (name, fallback) => (args.includes(name) ? args[args.indexOf(name) + 1] : fallback);

const out = path.resolve(value('--out', '.demo/library'));
if (flag('--clean')) removeTree(out);
const clips = ensureClips(path.join(path.dirname(out), 'clips'));
const n = createLibrary(out, clips);
console.log(`demo library: ${n} video files in ${out}`);
