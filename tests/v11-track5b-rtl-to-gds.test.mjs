import test from 'node:test';
import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { VERILOG_RTL_PRESETS } from '../apps/electrophysics-3d/src/bays/logic/verilogPresets.mjs';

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
    requestId: `v11-t5b-${payload.kind}`,
    workspaceId: 'soc',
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

test('Track 5B: SiliconTapeoutPanel exposes RTL->GDSII compiler flow & multi-corner STA panel', () => {
  const panel = readFileSync(path.join(repoRoot, 'apps', 'electrophysics-3d', 'src', 'ui', 'soc', 'SiliconTapeoutPanel.tsx'), 'utf8');
  assert.ok(panel.includes('tapeout-flow-rtl2gds'));
  assert.ok(panel.includes('track5b-multicorner-sta'));
  assert.ok(panel.includes('track5b-pnr-summary'));
});

test('Track 5B WASM: Verilog full_adder & counter3 compile to DRC/LVS-clean SKY130A GDSII + multi-corner STA', async (t) => {
  if (!existsSync(wasmPath)) { t.skip('ep_kernel_wasm.wasm not built in this Node-only environment'); return; }
  const byId = Object.fromEntries(VERILOG_RTL_PRESETS.map((p) => [p.id, p]));

  for (const id of ['full_adder_rtl', 'counter3_rtl']) {
    const resp = await dispatchWasm({
      kind: 'rtlToGds',
      verilogSource: byId[id].source,
      clockPeriodPs: 600,
    });
    assert.equal(resp.admitted, true, `${id} refused: ${resp.reason}`);
    const d = resp.data;
    assert.equal(d.drc.clean, true, `${id} DRC violations: ${JSON.stringify(d.drc.violations)}`);
    assert.equal(d.lvs.clean, true, `${id} LVS mismatches: ${JSON.stringify(d.lvs.mismatches)}`);
    assert.equal(d.gdsRoundTripVerified, true, `${id} GDSII round-trip failed`);
    assert.equal(d.signoffPass, true, `${id} signoff failed`);
    assert.ok(d.pnr.stdCellCount >= 8);
    assert.ok(d.pnr.totalWirelengthUm > 5.0);
    assert.ok(d.rcx.totalCapacitanceFf > 1.0);
    assert.equal(d.postRouteCorners.length, 3);
    const [ff, tt, ss] = d.postRouteCorners;
    assert.ok(ff.criticalPathPs <= tt.criticalPathPs && tt.criticalPathPs <= ss.criticalPathPs);
    assert.ok(ss.criticalPathPs > ff.criticalPathPs);

    // Verify valid binary GDSII HEADER record (0x0006 0x0002)
    const gds = Buffer.from(d.gdsiiBase64, 'base64');
    assert.equal(gds[0], 0x00);
    assert.equal(gds[1], 0x06);
    assert.equal(gds[2], 0x00);
    assert.equal(gds[3], 0x02);
  }

  // Fail-closed DRC defect injection must block signoff
  const bad = await dispatchWasm({
    kind: 'rtlToGds',
    verilogSource: byId.full_adder_rtl.source,
    injectDrcDefect: true,
  });
  assert.equal(bad.admitted, true);
  assert.equal(bad.data.drc.clean, false);
  assert.equal(bad.data.signoffPass, false);
});