import test from 'node:test';
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { existsSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const fixtureDir = path.join(repoRoot, 'tests', 'fixtures', 'external', 'kicad');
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
    requestId: `adv-kicad-${payload.kind}`,
    workspaceId: 'board',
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

test('Phase A1: vendored external KiCad fixtures match PROVENANCE.json SHA-256 and stay under 2 MB', () => {
  const prov = JSON.parse(readFileSync(path.join(fixtureDir, 'PROVENANCE.json'), 'utf8'));
  assert.equal(prov.schemaVersion, 'ep-external-provenance/1');
  let total = 0;
  for (const entry of prov.files) {
    const raw = readFileSync(path.join(fixtureDir, entry.file));
    total += raw.length;
    assert.equal(raw.length, entry.bytes, `${entry.file} byte size mismatch`);
    const actual = createHash('sha256').update(raw).digest('hex');
    assert.equal(actual, entry.sha256, `${entry.file} SHA-256 mismatch`);
    assert.ok(entry.license && entry.repoUrl.startsWith('https://github.com/'), `${entry.file} missing license/URL`);
    assert.match(entry.commitSha, /^[0-9a-f]{40}$/, `${entry.file} invalid commit SHA`);
  }
  assert.ok(total < 2 * 1024 * 1024, `external KiCad fixtures exceed 2 MB: ${total}`);
});

test('Phase A1 WASM: parses real third-party KiCad 5/8/9 boards and schematics + fails closed on malformed inputs', async (t) => {
  if (!existsSync(wasmPath)) { t.skip('ep_kernel_wasm.wasm not built'); return; }

  const buckPcb = readFileSync(path.join(fixtureDir, 'buck-converter.kicad_pcb'), 'utf8');
  const buckRes = await dispatchWasm({
    kind: 'pcbKicadRoundtrip',
    mode: 'import',
    kicadPcb: buckPcb,
    boardName: 'buck-converter',
  });
  assert.equal(buckRes.admitted, true, buckRes.reason ?? 'buck-converter import failed');
  assert.equal(buckRes.data.assembly.footprints.length, 16);
  assert.equal(buckRes.data.assembly.board.segments.length, 42);
  assert.ok(buckRes.data.assembly.pours.length >= 2);
  assert.ok(Array.isArray(buckRes.data.diagnostics));

  const stmPcb = readFileSync(path.join(fixtureDir, 'stm32f4-rev2.kicad_pcb'), 'utf8');
  const stmRes = await dispatchWasm({
    kind: 'pcbKicadRoundtrip',
    mode: 'import',
    kicadPcb: stmPcb,
    boardName: 'stm32f4-rev2',
  });
  assert.equal(stmRes.admitted, true, stmRes.reason ?? 'stm32f4-rev2 import failed');
  assert.equal(stmRes.data.assembly.board.stackup.layer_count, 4);
  assert.equal(stmRes.data.assembly.footprints.length, 54);
  assert.equal(stmRes.data.assembly.board.segments.length, 245);
  assert.equal(stmRes.data.assembly.board.vias.length, 67);

  for (const [file, minSyms, minWires] of [
    ['buck-converter.kicad_sch', 14, 38],
    ['openjbod-fan.kicad_sch', 25, 51],
    ['openjbod-top.kicad_sch', 21, 72],
  ]) {
    const raw = readFileSync(path.join(fixtureDir, file), 'utf8');
    const schRes = await dispatchWasm({ kind: 'pcbKicadSchRoundtrip', kicadSchText: raw });
    assert.equal(schRes.admitted, true, `${file}: ${schRes.reason ?? 'failed'}`);
    assert.equal(schRes.data.parsed.symbols.length, minSyms, `${file} symbols`);
    assert.equal(schRes.data.parsed.wires.length, minWires, `${file} wires`);
    assert.ok(Array.isArray(schRes.data.diagnostics));
  }

  // Fail-closed negative controls
  const badLayer = await dispatchWasm({
    kind: 'pcbKicadRoundtrip',
    mode: 'import',
    kicadPcb: '(kicad_pcb (version 20240108)\n  (segment (start 0 0) (end 5 0) (width 0.2) (layer "In3.Cu") (net 0))\n)',
  });
  assert.equal(badLayer.admitted, false);
  assert.match(badLayer.reason, /line 2.*In3\.Cu/);

  const badParen = await dispatchWasm({
    kind: 'pcbKicadRoundtrip',
    mode: 'import',
    kicadPcb: '(kicad_pcb\n  (net 0 "")\n',
  });
  assert.equal(badParen.admitted, false);
  assert.match(badParen.reason, /unclosed/);

  const badNan = await dispatchWasm({
    kind: 'pcbKicadRoundtrip',
    mode: 'import',
    kicadPcb: '(kicad_pcb (segment (start NaN 0) (end 5 0) (width 0.2) (layer "F.Cu")))',
  });
  assert.equal(badNan.admitted, false);
  assert.match(badNan.reason, /non-finite/);
});
