#!/usr/bin/env node
// Sets the app version in package.json, package-lock.json, src-tauri/Cargo.toml, src-tauri/tauri.conf.json and Cargo.lock.
// Usage: npm run bump -- 1.2.3   (or: patch | minor | major)
import { readFileSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const file = (name) => path.join(root, name);
const conf = JSON.parse(readFileSync(file('src-tauri/tauri.conf.json'), 'utf8'));
const current = conf.version;
const arg = process.argv[2];
if (!arg) {
  console.log(current);
  process.exit(0);
}

const [major, minor, patch] = current.split('.').map(Number);
const next =
  arg === 'patch' ? `${major}.${minor}.${patch + 1}` :
  arg === 'minor' ? `${major}.${minor + 1}.0` :
  arg === 'major' ? `${major + 1}.0.0` :
  arg;
if (!/^\d+\.\d+\.\d+$/.test(next)) {
  console.error(`bump: "${next}" is not x.y.z`);
  process.exit(1);
}

function replaceIn(name, pattern, replacement) {
  const text = readFileSync(file(name), 'utf8');
  const updated = text.replace(pattern, replacement);
  if (updated === text) {
    console.error(`bump: version not found in ${name}`);
    process.exit(1);
  }
  writeFileSync(file(name), updated);
}

replaceIn('package.json', /("version":\s*")[^"]+(")/, `$1${next}$2`);
// package-lock.json: the root "version" and packages[""].version (the first two "version" keys).
replaceIn('package-lock.json', /^(\s{2}"version":\s*")[^"]+(")/m, `$1${next}$2`);
replaceIn('package-lock.json', /(\n\s{4}"":\s*\{[^}]*?"version":\s*")[^"]+(")/, `$1${next}$2`);
replaceIn('src-tauri/tauri.conf.json', /("version":\s*")[^"]+(")/, `$1${next}$2`);
replaceIn('src-tauri/Cargo.toml', /^(version\s*=\s*")[^"]+(")/m, `$1${next}$2`);
replaceIn('Cargo.lock', /(name = "ha-backup-decrypt"\nversion = ")[^"]+(")/, `$1${next}$2`);
console.log(`${current} -> ${next}`);
