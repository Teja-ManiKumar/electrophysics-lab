import test from 'node:test';
import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseMillimetreOBJ } from '../js/scene/imported-obj-geometry.js';

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const wasmPath = path.join(repoRoot, 'apps', 'electrophysics-3d', 'public', 'wasm', 'ep_kernel_wasm.wasm');
const manifestPath = path.join(repoRoot, 'benchmarks', 'evidence', 'pass-l12-native-wasm-manifest.json');
const hasWasm = fs.existsSync(wasmPath);
const requireWasm = process.env.EP_REQUIRE_WASM === '1';

const encoder = new TextEncoder();
const decoder = new TextDecoder();

function sha256Hex(buf) {
  return crypto.createHash('sha256').update(buf).digest('hex');
}

async function loadWasmKernel() {
  assert.equal(fs.existsSync(wasmPath), true, `Missing WASM binary: ${wasmPath}`);
  const bytes = fs.readFileSync(wasmPath);
  const mod = await WebAssembly.compile(bytes);
  let instanceMem = null;
  const imports = {};
  for (const imp of WebAssembly.Module.imports(mod)) {
    if (!imports[imp.module]) imports[imp.module] = {};
    if (imp.kind !== 'function') continue;
    if (imp.name.includes('wbindgen_throw')) {
      imports[imp.module][imp.name] = (ptr, len) => {
        const msg = instanceMem ? decoder.decode(new Uint8Array(instanceMem.buffer, ptr, len)) : 'wasm panic';
        throw new Error(msg);
      };
    } else {
      imports[imp.module][imp.name] = () => 0;
    }
  }
  const instance = await WebAssembly.instantiate(mod, imports);
  const exp = instance.exports;
  instanceMem = exp.memory;

  function dispatchJson(reqStr) {
    const reqBytes = encoder.encode(reqStr);
    const ptr = exp.ep_wasm_alloc(reqBytes.length);
    try {
      new Uint8Array(exp.memory.buffer, ptr, reqBytes.length).set(reqBytes);
      const outLen = exp.ep_wasm_dispatch(ptr, reqBytes.length);
      const outPtr = exp.ep_wasm_out_ptr();
      const actualLen = exp.ep_wasm_out_len();
      const len = Math.min(outLen, actualLen);
      return decoder.decode(new Uint8Array(exp.memory.buffer, outPtr, len));
    } finally {
      exp.ep_wasm_free(ptr, reqBytes.length);
    }
  }

  function dispatchBinary(reqStr) {
    const reqBytes = encoder.encode(reqStr);
    const ptr = exp.ep_wasm_alloc(reqBytes.length);
    try {
      new Uint8Array(exp.memory.buffer, ptr, reqBytes.length).set(reqBytes);
      const outLen = exp.ep_wasm_dispatch_binary(ptr, reqBytes.length);
      const outPtr = exp.ep_wasm_bin_ptr();
      const actualLen = exp.ep_wasm_bin_len();
      const len = Math.min(outLen, actualLen);
      const copy = new Uint8Array(len);
      copy.set(new Uint8Array(exp.memory.buffer, outPtr, len));
      return copy;
    } finally {
      exp.ep_wasm_free(ptr, reqBytes.length);
    }
  }

  return { dispatchJson, dispatchBinary };
}

test('Pass L12 (TODO 7.2.1/7.2.2): native parity manifest integrity & OBJ parser fuzzing fail closed', () => {
  const manifest = JSON.parse(fs.readFileSync(manifestPath, 'utf8'));
  assert.deepEqual(manifest.labsCovered, ['logic', 'silicon', 'soc', 'pcb', 'quantum']);
  assert.equal(manifest.cases.length, 10);
  for (const item of manifest.cases) {
    assert.match(item.canonicalSha256, /^[a-f0-9]{64}$/, `Invalid SHA-256 on ${item.id}`);
    assert.ok(Number.isInteger(item.canonicalBytes) && item.canonicalBytes > 0);
  }
  assert.match(manifest.epwfBinary.sha256, /^[a-f0-9]{64}$/);
  assert.ok(Number.isInteger(manifest.epwfBinary.byteLen) && manifest.epwfBinary.byteLen > 0);

  let seed = 0x12345678n;
  const nextU32 = () => {
    seed ^= (seed << 13n) & 0xFFFFFFFFn;
    seed ^= seed >> 17n;
    seed ^= (seed << 5n) & 0xFFFFFFFFn;
    return Number(seed & 0xFFFFFFFFn);
  };
  const objAlpha = 'vfnt 0123456789.-/eENaNinf#\n\t';
  for (let i = 0; i < 120; i++) {
    const len = nextU32() % 180;
    let s = '';
    for (let j = 0; j < len; j++) {
      s += objAlpha[nextU32() % objAlpha.length];
    }
    try {
      parseMillimetreOBJ(s);
    } catch (err) {
      assert.ok(err instanceof Error, 'OBJ parser must throw structured Error');
    }
  }
});

test(
  'Pass L12 (TODO 7.2.1): wasm32 matches native desktop bit-for-bit across all 5 labs & EPWF binary',
  { skip: !hasWasm && !requireWasm && 'ep_kernel_wasm.wasm not built in this Node-only environment' },
  async () => {
    const manifest = JSON.parse(fs.readFileSync(manifestPath, 'utf8'));
    const kernel = await loadWasmKernel();

    for (const item of manifest.cases) {
      const reqStr = JSON.stringify(item.request);
      const normalizeRaw = (raw) => {
        const obj = JSON.parse(raw);
        assert.equal(obj.admitted, true, `WASM refused ${item.id}: ${raw}`);
        assert.equal(obj.backend, 'wasm');
        return raw
          .replaceAll('"backend":"wasm"', '"backend":"parity"')
          .replaceAll('ep-kernel/wasm', 'ep-kernel/parity')
          .replace(/"frameId":\d+/g, '"frameId":0');
      };
      const canonical = normalizeRaw(kernel.dispatchJson(reqStr));
      const canonical2 = normalizeRaw(kernel.dispatchJson(reqStr));
      assert.equal(canonical, canonical2, `WASM non-deterministic on ${item.id}`);
      assert.equal(
        Buffer.byteLength(canonical, 'utf8'),
        item.canonicalBytes,
        `Byte-length mismatch on ${item.id} (${item.lab})`
      );
      const wasmSha = sha256Hex(Buffer.from(canonical, 'utf8'));
      assert.equal(
        wasmSha,
        item.canonicalSha256,
        `Native-vs-WASM bit-exact divergence on ${item.id} (${item.lab})`
      );
    }

    const epwfReqStr = JSON.stringify(manifest.epwfBinary.request);
    const bin1 = kernel.dispatchBinary(epwfReqStr);
    const bin2 = kernel.dispatchBinary(epwfReqStr);
    assert.equal(Buffer.compare(bin1, bin2), 0, 'WASM EPWF binary non-deterministic');
    assert.equal(bin1.length, manifest.epwfBinary.byteLen, 'EPWF byte length mismatch');
    assert.equal(sha256Hex(bin1), manifest.epwfBinary.sha256, 'EPWF binary SHA-256 mismatch vs native');
  }
);

test(
  'Pass L12 (TODO 7.2.2): live WASM JSON dispatcher fails closed under hostile payloads',
  { skip: !hasWasm && !requireWasm && 'ep_kernel_wasm.wasm not built in this Node-only environment' },
  async () => {
    const kernel = await loadWasmKernel();
    const hostileWasmPayloads = [
      '',
      '{',
      'null',
      '{"version":"bad","requestId":"x","workspaceId":"logic","payload":{"kind":"logicAnalyze"}}',
      '{"version":"ep-kernel/live/1","requestId":"x","workspaceId":"silicon","payload":{"kind":"thermalStep","cols":500,"rows":500,"dtS":0.01,"steps":1,"powerW":1.0}}',
      '{"version":"ep-kernel/live/1","requestId":"x","workspaceId":"quantum","payload":{"kind":"quantumQasm","qasm":"INVALID","seed":1,"readoutFidelity":1.0}}',
    ];
    for (const payload of hostileWasmPayloads) {
      const raw = kernel.dispatchJson(payload);
      const parsed = JSON.parse(raw);
      assert.equal(parsed.admitted, false, `WASM must refuse hostile payload: ${payload}`);
    }
  }
);