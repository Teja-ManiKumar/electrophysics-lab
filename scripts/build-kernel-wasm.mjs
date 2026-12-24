import { execFileSync } from 'node:child_process';
import { copyFileSync, existsSync, mkdirSync, readFileSync, statSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { gzipSync } from 'node:zlib';

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const targetDir = process.env.CARGO_TARGET_DIR
  ? path.resolve(process.env.CARGO_TARGET_DIR)
  : path.join(repoRoot, 'target');

execFileSync(
  'cargo',
  ['build', '-p', 'ep-kernel-wasm', '--target', 'wasm32-unknown-unknown', '--release'],
  { cwd: repoRoot, stdio: 'inherit' }
);

const builtWasm = path.join(targetDir, 'wasm32-unknown-unknown', 'release', 'ep_kernel_wasm.wasm');
if (!existsSync(builtWasm)) {
  throw new Error(`Expected WASM binary not found at ${builtWasm}`);
}

const outDir = path.join(repoRoot, 'apps', 'electrophysics-3d', 'public', 'wasm');
mkdirSync(outDir, { recursive: true });
const outFile = path.join(outDir, 'ep_kernel_wasm.wasm');
copyFileSync(builtWasm, outFile);

const bytes = readFileSync(outFile);
if (!WebAssembly.validate(bytes)) {
  throw new Error(`Built ep_kernel_wasm.wasm failed WebAssembly.validate() at ${outFile}`);
}

const sizeBytes = statSync(outFile).size;
const gzipBytes = gzipSync(bytes, { level: 6 }).length;
const rawMib = (sizeBytes / (1024 * 1024)).toFixed(2);
const rawKib = (sizeBytes / 1024).toFixed(1);
const gzMib = (gzipBytes / (1024 * 1024)).toFixed(2);
console.log(
  `Built ep_kernel_wasm.wasm (${rawKib} KiB / ${rawMib} MiB raw, ${gzMib} MiB gzip, telemetry-only uncapped) -> ${outFile}`
);