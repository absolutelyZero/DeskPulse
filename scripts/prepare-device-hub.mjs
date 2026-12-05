import { execFileSync } from 'node:child_process';
import { copyFileSync, mkdirSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

const project = fileURLToPath(new URL('../', import.meta.url));
const options = { cwd: project };
const target = process.env.TAURI_ENV_TARGET_TRIPLE || execFileSync('rustc', ['-vV'], {
  ...options, encoding: 'utf8',
}).match(/^host: (.+)$/m)?.[1];

if (!target) throw new Error('无法识别互传后台服务的构建目标');

const release = process.env.TAURI_ENV_DEBUG !== 'true';
const profile = release ? 'release' : 'debug';
const { target_directory: cargoTargetDir } = JSON.parse(execFileSync(
  'cargo', ['metadata', '--locked', '--no-deps', '--format-version', '1'],
  { ...options, encoding: 'utf8' },
));
const output = join(project, 'src-tauri', 'binaries');
mkdirSync(output, { recursive: true });

function prepare(triple) {
  const executable = triple.includes('windows') ? 'device-hub-daemon.exe' : 'device-hub-daemon';
  const args = ['build', '--locked', '-p', 'device-hub-daemon', '--target', triple];
  if (release) args.push('--release');
  const env = triple.endsWith('apple-darwin')
    ? { ...process.env, MACOSX_DEPLOYMENT_TARGET: process.env.MACOSX_DEPLOYMENT_TARGET || '12.3' }
    : process.env;
  execFileSync('cargo', args, { ...options, env, stdio: 'inherit' });
  const destination = join(output, `device-hub-daemon-${triple}${triple.includes('windows') ? '.exe' : ''}`);
  copyFileSync(join(cargoTargetDir, triple, profile, executable), destination);
  return destination;
}

if (target === 'universal-apple-darwin') {
  const slices = ['aarch64-apple-darwin', 'x86_64-apple-darwin'].map(prepare);
  execFileSync('lipo', ['-create', ...slices, '-output', join(output, 'device-hub-daemon-universal-apple-darwin')], {
    ...options, stdio: 'inherit',
  });
} else {
  prepare(target);
}
