#!/usr/bin/env node
// Writes latest.json for the updater plugin.
// Usage: node scripts/release-manifest.mjs <version> <exe> <download-url> <notes-file> > latest.json
import { readFileSync } from 'node:fs';

const [version, exe, url, notesFile] = process.argv.slice(2);
if (!version || !exe || !url) {
  console.error('usage: release-manifest.mjs <version> <exe> <download-url> [notes-file]');
  process.exit(1);
}
const manifest = {
  version,
  notes: notesFile ? readFileSync(notesFile, 'utf8').trim() : '',
  pub_date: new Date().toISOString().replace(/\.\d{3}Z$/, 'Z'),
  platforms: {
    'windows-x86_64': {
      signature: readFileSync(`${exe}.sig`, 'utf8').trim(),
      url,
    },
  },
};
process.stdout.write(`${JSON.stringify(manifest, null, 2)}\n`);
