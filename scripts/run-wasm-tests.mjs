import { spawnSync } from 'node:child_process';
import { existsSync, readdirSync, readFileSync, statSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const wasmPath = path.join(repoRoot, 'apps', 'electrophysics-3d', 'public', 'wasm', 'ep_kernel_wasm.wasm');

if (!existsSync(wasmPath) || statSync(wasmPath).size < 1024) {
  console.error(`ERROR: Built WASM kernel missing or empty at ${wasmPath}. Run "node scripts/build-kernel-wasm.mjs" first.`);
  process.exit(1);
}

const testsDir = path.join(repoRoot, 'tests');
const wasmTestFiles = readdirSync(testsDir)
  .filter((f) => f.endsWith('.test.mjs'))
  .sort()
  .map((f) => path.join('tests', f))
  .filter((rel) => readFileSync(path.join(repoRoot, rel), 'utf8').includes('ep_kernel_wasm.wasm'));

if (wasmTestFiles.length === 0) {
  console.error('ERROR: No WASM-backed test files discovered under tests/.');
  process.exit(1);
}

console.log(`Running ${wasmTestFiles.length} WASM-backed test suites (zero-skip enforced)...`);
const res = spawnSync(process.execPath, ['--test', '--test-reporter=tap', ...wasmTestFiles], {
  cwd: repoRoot,
  encoding: 'utf8',
  env: { ...process.env, EP_REQUIRE_WASM: '1' },
});

const out = (res.stdout ?? '') + (res.stderr ?? '');
const extract = (label) => {
  const m = out.match(new RegExp(`^# ${label}\\s+(\\d+)`, 'm'));
  return m ? Number(m[1]) : 0;
};

const total = extract('tests');
const pass = extract('pass');
const fail = extract('fail');
const skipped = extract('skipped');

const interesting = out
  .split('\n')
  .filter((line) => /^(not ok |# tests|# pass|# fail|# skipped|ok .*# SKIP)/.test(line));
if (interesting.length > 0) console.log(interesting.join('\n'));

console.log(`WASM suite summary: tests=${total} pass=${pass} fail=${fail} skipped=${skipped}`);

if (res.status !== 0 || fail > 0) {
  console.error('ERROR: One or more WASM-backed tests failed.');
  process.exit(res.status || 1);
}
if (skipped > 0) {
  console.error(`ERROR: ${skipped} WASM-backed test(s) were skipped. Built-WASM CI forbids silent skips.`);
  process.exit(1);
}
if (pass === 0) {
  console.error('ERROR: Zero WASM tests executed.');
  process.exit(1);
}