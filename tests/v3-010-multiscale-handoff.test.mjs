import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  BOUNDARY_STATUS,
  createInitialDrilldownState,
  stepScaleDown,
  stepScaleUp,
  createLiveBoundaryGraph,
  markBoundaryStale,
  buildMultiScaleHandoffPayload,
  applySolvedBoundaryResult,
} from '../apps/electrophysics-3d/src/bays/cad/multiScaleDrilldownModel.mjs';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const wasmPath = path.join(root, 'apps', 'electrophysics-3d', 'public', 'wasm', 'ep_kernel_wasm.wasm');

async function loadWasmDispatcher() {
  const bytes = fs.readFileSync(wasmPath);
  const mod = await WebAssembly.compile(bytes);
  const decoder = new TextDecoder();
  const encoder = new TextEncoder();
  const imports = {};
  for (const imp of WebAssembly.Module.imports(mod)) {
    if (!imports[imp.module]) imports[imp.module] = {};
    if (imp.kind !== 'function') continue;
    imports[imp.module][imp.name] = () => 0;
  }
  const inst = await WebAssembly.instantiate(mod, imports);
  const exp = inst.exports;
  return (workspaceId, payload) => {
    const reqJson = JSON.stringify({
      version: 'ep-kernel/live/1',
      requestId: `v3-010-${workspaceId}`,
      workspaceId,
      payload,
    });
    const reqBytes = encoder.encode(reqJson);
    const ptr = exp.ep_wasm_alloc(reqBytes.length);
    try {
      new Uint8Array(exp.memory.buffer, ptr, reqBytes.length).set(reqBytes);
      const outLen = exp.ep_wasm_dispatch(ptr, reqBytes.length);
      const outPtr = exp.ep_wasm_out_ptr();
      const len = Math.min(outLen, exp.ep_wasm_out_len());
      return JSON.parse(decoder.decode(new Uint8Array(exp.memory.buffer, outPtr, len)));
    } finally {
      exp.ep_wasm_free(ptr, reqBytes.length);
    }
  };
}

test('V3-010: drill Board -> Package -> Die -> MOSFET, mutate W, re-solve live in WASM & propagate power/temp back to Board', async (t) => {
  if (!fs.existsSync(wasmPath)) {
    if (process.env.EP_REQUIRE_WASM === '1') {
      assert.fail(`EP_REQUIRE_WASM=1 but missing ${wasmPath}`);
    }
    t.skip('ep_kernel_wasm.wasm not built in plain Node CI (verified in WASM job with EP_REQUIRE_WASM=1)');
    return;
  }
  const dispatchWasm = await loadWasmDispatcher();

  // Start at PCB, drill down to Device (MOSFET)
  let drill = createInitialDrilldownState({ level: 'pcb', activeNetId: 'VDD_CORE', railVoltageV: 1.8, junctionTempC: 35.0 });
  drill = stepScaleDown(drill).state; // package
  drill = stepScaleDown(drill).state; // die
  drill = stepScaleDown(drill).state; // device
  assert.equal(drill.level, 'device');

  let graph = createLiveBoundaryGraph({ canonicalNet: 'VDD_CORE', vUpperV: 1.8, tUpperC: 35.0, transistorWUm: 2.0 });
  assert.equal(graph.boundaryStatus, BOUNDARY_STATUS.BOUNDARY_STALE);

  // Baseline solve at W = 2.0 um
  const resp1 = dispatchWasm('silicon', buildMultiScaleHandoffPayload(graph, 'pcb', 'device', drill.connectedPorts));
  assert.equal(resp1.admitted, true, `baseline handoff failed: ${JSON.stringify(resp1)}`);
  graph = applySolvedBoundaryResult(graph, resp1.data);
  assert.equal(graph.boundaryStatus, BOUNDARY_STATUS.CONVERGED);
  assert.ok(graph.electricalMismatchRel < 1e-6);
  assert.ok(graph.thermalMismatchRel < 1e-6);
  const pBoardBase = graph.pBoardTotalW;
  const tDieBase = graph.tLowerC;

  // Mutate transistor width W -> 5.0 um; boundary must immediately flip to BOUNDARY_STALE
  graph = markBoundaryStale(graph, { transistorWUm: 5.0 });
  assert.equal(graph.boundaryStatus, BOUNDARY_STATUS.BOUNDARY_STALE);

  // Step back up Device -> Die -> Package -> PCB and re-solve live
  drill = stepScaleUp(drill).state; // die
  drill = stepScaleUp(drill).state; // package
  drill = stepScaleUp(drill).state; // pcb
  assert.equal(drill.level, 'pcb');

  const resp2 = dispatchWasm('board', buildMultiScaleHandoffPayload(graph, 'device', 'pcb', drill.connectedPorts));
  assert.equal(resp2.admitted, true);
  graph = applySolvedBoundaryResult(graph, resp2.data);
  assert.equal(graph.boundaryStatus, BOUNDARY_STATUS.CONVERGED);
  assert.ok(graph.pBoardTotalW > pBoardBase * 2.0, `expected >2x board power, got ${graph.pBoardTotalW} vs ${pBoardBase}`);
  assert.ok(graph.tLowerC > tDieBase, `expected higher junction temp, got ${graph.tLowerC} vs ${tDieBase}`);

  // Negative control: stale revision refused fail-closed by WASM kernel
  const stalePayload = buildMultiScaleHandoffPayload(graph, 'device', 'pcb', drill.connectedPorts);
  stalePayload.expectedRevision = graph.revision + 99;
  const staleResp = dispatchWasm('board', stalePayload);
  assert.equal(staleResp.admitted, false);
  assert.match(staleResp.reason, /BOUNDARY_STALE/);
});