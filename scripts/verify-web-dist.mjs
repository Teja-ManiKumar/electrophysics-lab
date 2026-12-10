import { existsSync, readFileSync, statSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const distDir = path.join(repoRoot, 'apps', 'electrophysics-3d', 'dist');
const indexHtml = path.join(distDir, 'index.html');
const distWasm = path.join(distDir, 'wasm', 'ep_kernel_wasm.wasm');

if (!existsSync(indexHtml)) {
  console.error(`ERROR: Missing built frontend entrypoint at ${indexHtml}`);
  process.exit(1);
}
if (!existsSync(distWasm)) {
  console.error(`ERROR: Missing WASM kernel in Vite output (${distWasm}). Run "npm run build:wasm" before "npm run build".`);
  process.exit(1);
}

const bytes = readFileSync(distWasm);
const isWasmMagic = bytes.length > 1024 && bytes[0] === 0x00 && bytes[1] === 0x61 && bytes[2] === 0x73 && bytes[3] === 0x6d;
if (!isWasmMagic) {
  console.error(`ERROR: ${distWasm} is not a valid WebAssembly binary (size=${bytes.length}).`);
  process.exit(1);
}
if (!WebAssembly.validate(bytes)) {
  console.error(`ERROR: WebAssembly.validate() rejected ${distWasm}.`);
  process.exit(1);
}

const kb = (statSync(distWasm).size / 1024).toFixed(1);
console.log(`OK: Verified Vite dist includes valid ep_kernel_wasm.wasm (${kb} KiB)`);