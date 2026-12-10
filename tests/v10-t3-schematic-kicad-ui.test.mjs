import test from 'node:test';
import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  buildOrthogonalWirePath,
  buildSchematicErcPayload,
  computeSchematicNetWires,
  defaultSchematicPosition,
} from '../apps/electrophysics-3d/src/bays/board/schematicCaptureModel.mjs';
import { createUsbMcu4LayerPreset } from '../apps/electrophysics-3d/src/bays/board/pcbLayoutModel.mjs';

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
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
    requestId: `v10-t3-ui-${payload.kind}`,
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

test('v10.0 Track 3 Phase 2: orthogonal schematic capture model, UI hooks & contracts are wired', () => {
  const comps = [
    { id: 'r1', kind: 'resistor', label: 'R1', valueOhm: 1000, netA: 'VDD', netB: 'MID' },
    { id: 'r2', kind: 'resistor', label: 'R2', valueOhm: 1000, netA: 'MID', netB: 'GND' },
  ];
  const pos = { r1: defaultSchematicPosition(0), r2: defaultSchematicPosition(1) };
  const wires = computeSchematicNetWires(comps, pos);
  assert.ok(wires.some((w) => w.net === 'MID' && w.path.startsWith('M ')));
  assert.ok(wires.some((w) => w.net === 'VDD'));
  assert.ok(wires.some((w) => w.net === 'GND'));
  assert.equal(buildOrthogonalWirePath(10, 20, 50, 80), 'M 10 20 L 30 20 L 30 80 L 50 80');

  const contracts = readFileSync(path.join(repoRoot, 'apps', 'electrophysics-3d', 'src', 'desktop', 'contracts.ts'), 'utf8');
  const pcbUi = readFileSync(path.join(repoRoot, 'apps', 'electrophysics-3d', 'src', 'ui', 'board', 'PcbEditorPanel.tsx'), 'utf8');
  const schUi = readFileSync(path.join(repoRoot, 'apps', 'electrophysics-3d', 'src', 'ui', 'board', 'SchematicCapturePanel.tsx'), 'utf8');
  const boardStudio = readFileSync(path.join(repoRoot, 'apps', 'electrophysics-3d', 'src', 'ui', 'board', 'BoardStudio.tsx'), 'utf8');

  assert.ok(contracts.includes("kind: 'pcbKicadRoundtrip'") && contracts.includes("kind: 'schematicErc'"));
  assert.ok(pcbUi.includes('pcb-export-kicad-btn') && pcbUi.includes('pcb-import-kicad-btn'));
  assert.ok(schUi.includes('wp101-schematic-svg') && schUi.includes('schematic-erc-badge') && schUi.includes('schematic-tool-wire'));
  assert.ok(schUi.includes('ercSeqRef') && schUi.includes('ERC REFUSED') && schUi.includes('getScreenCTM'), 'SchematicCapturePanel must guard stale ERC verdicts and use SVG getScreenCTM()');
  assert.ok(boardStudio.includes('<SchematicCapturePanel'));
});

test('v10.0 Track 3 Phase 2: live WASM schematicErc & KiCad roundtrip execute cleanly from model payloads', async (t) => {
  if (!existsSync(wasmPath)) { t.skip('ep_kernel_wasm.wasm not built in this Node-only environment'); return; }
  const payload = buildSchematicErcPayload([
    { id: 'r1', kind: 'resistor', label: 'R1', valueOhm: 1000, netA: 'VDD', netB: 'MID' },
    { id: 'r2', kind: 'resistor', label: 'R2', valueOhm: 1000, netA: 'MID', netB: 'GND' },
  ], 5.0);
  const ercRes = await dispatchWasm(payload);
  assert.equal(ercRes.admitted, true);
  assert.equal(ercRes.data.erc.clean, true);

  const preset = createUsbMcu4LayerPreset();
  const exp = await dispatchWasm({ kind: 'pcbKicadRoundtrip', mode: 'export', assembly: preset });
  assert.equal(exp.admitted, true);
  const imp = await dispatchWasm({ kind: 'pcbKicadRoundtrip', mode: 'import', kicadPcb: exp.data.kicadPcb, boardName: 'ui_rt' });
  assert.equal(imp.admitted, true);
  assert.equal(imp.data.assembly.footprints.length, preset.footprints.length);
});