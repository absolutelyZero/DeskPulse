import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const project = fileURLToPath(new URL('../', import.meta.url));
const cli = fileURLToPath(new URL('../node_modules/@tauri-apps/cli/tauri.js', import.meta.url));
const args = process.argv.slice(2);
const result = process.platform === 'darwin'
  ? spawnSync('/bin/bash', ['scripts/tauri-local.sh', ...args], { cwd: project, stdio: 'inherit' })
  : spawnSync(process.execPath, [cli, ...args], { cwd: project, stdio: 'inherit' });

if (result.error) console.error(result.error.message);
process.exitCode = result.status ?? 1;
