import { spawnSync } from 'node:child_process';
import { readFileSync, statSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const [directory, notesFile] = process.argv.slice(2);
if (!directory || !process.env.TAURI_SIGNING_PRIVATE_KEY_PATH) {
  console.error('Set TAURI_SIGNING_PRIVATE_KEY_PATH and run npm run updater:manifest -- <release-assets> [notes-file].');
  process.exit(1);
}

const cli = fileURLToPath(new URL('../node_modules/@tauri-apps/cli/tauri.js', import.meta.url));
const { version } = JSON.parse(readFileSync(new URL('../src-tauri/tauri.conf.json', import.meta.url), 'utf8'));
const notes = notesFile ? readFileSync(notesFile, 'utf8').trim() : '';
const releaseUrl = `https://github.com/ptylll/DeskPulse/releases/download/v${version}/`;
const assets = [
  ['DeskPulse.app.tar.gz', 'darwin-aarch64', 'darwin-x86_64'],
  [`DeskPulse_${version}_x64-setup.exe`, 'windows-x86_64'],
  [`DeskPulse_${version}_arm64-setup.exe`, 'windows-aarch64'],
];

const assetDirectory = resolve(directory);
for (const [filename] of assets) {
  const path = join(assetDirectory, filename);
  if (!statSync(path).isFile()) throw new Error(`Missing updater package: ${path}`);
}

const platforms = {};
for (const [filename, ...targets] of assets) {
  const path = join(assetDirectory, filename);
  const result = spawnSync(process.execPath, [cli, 'signer', 'sign', '--app-version', version, path], { stdio: 'inherit' });
  if (result.error) throw result.error;
  if (result.status !== 0) throw new Error(`Unable to sign ${filename}`);
  const signature = readFileSync(`${path}.sig`, 'utf8').trim();
  if (!signature) throw new Error(`Empty signature for ${filename}`);
  for (const target of targets) {
    platforms[target] = { signature, url: new URL(filename, releaseUrl).href };
  }
}
const manifest = { version, notes, platforms };
writeFileSync(join(assetDirectory, 'latest.json'), `${JSON.stringify(manifest, null, 2)}\n`);
