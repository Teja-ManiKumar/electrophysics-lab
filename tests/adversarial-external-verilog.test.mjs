import test from 'node:test';
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { existsSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const fixtureDir = path.join(repoRoot, 'tests', 'fixtures', 'external', 'verilog');
const wasmPath = path.join(repoRoot, 'apps', 'electrophysics-3d', 'public', 'wasm', 'ep_kernel_wasm.wasm');
const encoder = new TextEncoder();
const decoder = new TextDecoder();

let cachedExp = null;
async function dispatchWasm(payload) {
  if (!cachedExp) {
    const mod = await WebAssembly.compile(readFileSync(wasmPath));
    let mem = null;
    const imports = {};
    for (const imp of WebAssembly.Module.imports(mod)) {
      if (!imports[imp.module]) imports[imp.module] = {};
      if (imp.kind !== 'function') continue;
      imports[imp.module][imp.name] = imp.name.includes('wbindgen_throw')
        ? (ptr, len) => { throw new Error(decoder.decode(new Uint8Array(mem.buffer, ptr, len))); }
        : () => 0;
    }
    const inst = await WebAssembly.instantiate(mod, imports);
    mem = inst.exports.memory;
    cachedExp = inst.exports;
  }
  const reqBytes = encoder.encode(JSON.stringify({
    version: 'ep-kernel/live/1',
    requestId: `adv-verilog-${payload.kind}`,
    workspaceId: 'logic',
    payload,
  }));
  const ptr = cachedExp.ep_wasm_alloc(reqBytes.length);
  try {
    new Uint8Array(cachedExp.memory.buffer, ptr, reqBytes.length).set(reqBytes);
    const outLen = cachedExp.ep_wasm_dispatch(ptr, reqBytes.length);
    const outPtr = cachedExp.ep_wasm_out_ptr();
    const len = Math.min(outLen, cachedExp.ep_wasm_out_len());
    return JSON.parse(decoder.decode(new Uint8Array(cachedExp.memory.buffer, outPtr, len)));
  } finally {
    cachedExp.ep_wasm_free(ptr, reqBytes.length);
  }
}

test('Phase A2: vendored external Verilog fixtures match PROVENANCE.json SHA-256', () => {
  const prov = JSON.parse(readFileSync(path.join(fixtureDir, 'PROVENANCE.json'), 'utf8'));
  assert.equal(prov.schemaVersion, 'ep-external-provenance/1');
  for (const entry of prov.files) {
    const raw = readFileSync(path.join(fixtureDir, entry.file));
    assert.equal(raw.length, entry.bytes, `${entry.file} byte size mismatch`);
    const actual = createHash('sha256').update(raw).digest('hex');
    assert.equal(actual, entry.sha256, `${entry.file} SHA-256 mismatch`);
    assert.equal(entry.license, 'Apache-2.0');
    assert.match(entry.commitSha, /^[0-9a-f]{40}$/);
  }
});

test('Phase A2 WASM: elaborates real third-party Apache-2.0 Verilog modules and fails closed on unsupported SV', async (t) => {
  if (!existsSync(wasmPath)) { t.skip('ep_kernel_wasm.wasm not built'); return; }

  const prov = JSON.parse(readFileSync(path.join(fixtureDir, 'PROVENANCE.json'), 'utf8'));
  for (const entry of prov.files) {
    const src = readFileSync(path.join(fixtureDir, entry.file), 'utf8');
    const res = await dispatchWasm({
      kind: 'rtlCompile',
      files: { [entry.file]: src },
      topModule: entry.topModule,
      strictSynthesis: true,
    });
    assert.equal(res.admitted, true, `${entry.file} failed: ${res.reason}`);
    assert.equal(res.data.moduleName, entry.topModule);
  }

  // Unsupported SystemVerilog procedural fork/join must fail closed with source location
  const badSv = await dispatchWasm({
    kind: 'rtlCompile',
    files: { 'bad_sv.sv': 'module bad_sv(input logic clk);\n  always @(posedge clk) fork\n    a = 1;\n  join\nendmodule\n' },
    strictSynthesis: true,
  });
  assert.equal(badSv.admitted, false);
  assert.match(badSv.reason, /bad_sv\.sv:/);
});
