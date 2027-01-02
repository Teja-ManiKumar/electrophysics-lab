// WP-10.1 Hard Acceptance Gate — Linked 3D breadboard, PCB and schematic studio
// Verifies canonical tie-strip netlist parity across all 3 views, shorted power
// rail fault reporting, undo/redo history, WASM ep-kernel DC solve, and sealed
// .eplab round-trip + v4/v5 backward compatibility.
import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const SYNC_PATH = path.join(ROOT, 'apps', 'electrophysics-3d', 'src', 'bays', 'board', 'schematicSync.js');
const PROJ_PATH = path.join(ROOT, 'apps', 'electrophysics-3d', 'src', 'state', 'project.js');
const WASM_PATH = path.join(ROOT, 'apps', 'electrophysics-3d', 'public', 'wasm', 'ep_kernel_wasm.wasm');

async function importDataModule(filePath) {
  const src = fs.readFileSync(filePath, 'utf8');
  return import(`data:text/javascript;base64,${Buffer.from(src, 'utf8').toString('base64')}`);
}

async function loadWasmDispatcher() {
  if (!fs.existsSync(WASM_PATH)) {
    if (process.env.EP_REQUIRE_WASM === '1') {
      throw new Error(`EP_REQUIRE_WASM=1 set, but compiled WASM is missing at ${WASM_PATH}`);
    }
    return null;
  }
  const bytes = fs.readFileSync(WASM_PATH);
  const mod = await WebAssembly.compile(bytes);
  const imports = {};
  for (const imp of WebAssembly.Module.imports(mod)) {
    imports[imp.module] ??= {};
    if (imp.kind === 'function') imports[imp.module][imp.name] = () => 0;
  }
  const inst = await WebAssembly.instantiate(mod, imports);
  const exp = inst.exports;
  const enc = new TextEncoder();
  const dec = new TextDecoder();
  return (payload, requestId = 'wp101-node-test') => {
    const reqStr = JSON.stringify({
      version: 'ep-kernel/live/1',
      requestId,
      workspaceId: 'board',
      payload,
    });
    const reqBytes = enc.encode(reqStr);
    const ptr = exp.ep_wasm_alloc(reqBytes.length);
    new Uint8Array(exp.memory.buffer, ptr, reqBytes.length).set(reqBytes);
    const outLen = exp.ep_wasm_dispatch(ptr, reqBytes.length);
    exp.ep_wasm_free(ptr, reqBytes.length);
    const outPtr = exp.ep_wasm_out_ptr();
    return JSON.parse(dec.decode(new Uint8Array(exp.memory.buffer, outPtr, outLen)));
  };
}

test('WP-10.1: canonical tie-strip netlist matches across Breadboard, Schematic, and PCB and solves via WASM ep-kernel', async (t) => {
  const sync = await importDataModule(SYNC_PATH);
  const dispatch = await loadWasmDispatcher();
  if (!dispatch) {
    t.skip('ep_kernel_wasm.wasm not built in this Node-only environment');
    return;
  }

  // Internal tie-strip check: A10..E10 share col_top_10; F10..J10 share col_bot_10 across trench
  assert.equal(sync.tieStripForHole('A10'), 'col_top_10');
  assert.equal(sync.tieStripForHole('E10'), 'col_top_10');
  assert.equal(sync.tieStripForHole('F10'), 'col_bot_10');
  assert.notEqual(sync.tieStripForHole('E10'), sync.tieStripForHole('F10'));

  const netlist = sync.buildCanonicalBoardNetlist(sync.DEFAULT_BOARD_STATE);
  assert.equal(netlist.powerRailShort, false);
  assert.equal(netlist.views.breadboard.netlistFingerprint, netlist.views.schematic.netlistFingerprint);
  assert.equal(netlist.views.schematic.netlistFingerprint, netlist.views.pcb.netlistFingerprint);

  // Solve live via standalone Rust/WASM ep-kernel circuitDc
  const resp = dispatch(netlist.mnaPayload);
  assert.equal(resp.admitted, true);
  assert.equal(resp.backend, 'wasm');
  const vMid = resp.data.nodes.col_top_10;
  assert.ok(vMid > 0.5 && vMid < 4.5, `expected physical divider node voltage, got ${vMid}`);
  const branches = sync.deriveBranchTelemetry(netlist, resp.data.nodes);
  assert.ok(branches.r1.currentMa > 1.0, 'R1 must draw positive current');
  assert.ok(branches.r2.currentMa > 0.5, 'R2 must draw positive current');
});

test('WP-10.1: shorted power rails report explicit POWER_RAIL_SHORT fault and undo/redo preserves history', async () => {
  const sync = await importDataModule(SYNC_PATH);
  const shorted = sync.commitBoardEdit(sync.DEFAULT_BOARD_STATE, {
    jumpers: [...sync.DEFAULT_BOARD_STATE.jumpers, { id: 'j_short', from: 'top+', to: 'top-', color: '#ef4444' }],
  });
  const badNet = sync.buildCanonicalBoardNetlist(shorted);
  assert.equal(badNet.powerRailShort, true);
  assert.match(badNet.fault, /POWER_RAIL_SHORT/);
  assert.equal(badNet.mnaPayload, null);

  // Undo restores clean unshorted board; redo re-applies
  const undone = sync.undoBoardEdit(shorted);
  assert.ok(undone);
  assert.equal(sync.buildCanonicalBoardNetlist(undone).powerRailShort, false);
  const redone = sync.redoBoardEdit(undone);
  assert.ok(redone);
  assert.equal(sync.buildCanonicalBoardNetlist(redone).powerRailShort, true);
});

test('WP-10.1: .eplab seals and restores custom board workspace while remaining backward-compatible with v5 5-workspace files', async () => {
  const proj = await importDataModule(PROJ_PATH);
  const sync = await importDataModule(SYNC_PATH);
  const manifest = JSON.parse(fs.readFileSync(path.join(ROOT, 'data', 'reference-library', 'MANIFEST.json'), 'utf8'));
  const customBoard = sync.commitBoardEdit(sync.DEFAULT_BOARD_STATE, {
    viewMode: 'pcb',
    supplyV: 3.3,
    components: [
      ...sync.DEFAULT_BOARD_STATE.components,
      { id: 'r_extra', kind: 'resistor', label: 'R3', valueOhm: 4700, pinA: 'E14', pinB: 'top-', rotationDeg: 0 },
    ],
  });

  const snapshot = {
    components: [],
    wires: [],
    probes: [],
    quantum: { pulses: { amplitude: 25, sigmaNs: 7.5, beta: 0 }, modality: 'fridge' },
    logic: null,
    board: {
      viewMode: customBoard.viewMode,
      supplyV: customBoard.supplyV,
      components: customBoard.components,
      jumpers: customBoard.jumpers,
      selectedProbeNet: customBoard.selectedProbeNet,
    },
    experiments: [],
    session: {
      workspace: 'board',
      vddSlider: 1.8,
      drivePowerMW: 5,
      bay1Mode: 'fridge',
      npuAttached: false,
      peelDepth: 0,
      sandboxOpen: false,
      activeBay: 0,
    },
  };

  const sealed = await proj.buildEplabProject(snapshot, {
    name: 'wp101-board-demo.eplab',
    referenceLibraryLockedAt: manifest.generatedAt,
  });
  assert.equal(sealed.project.workspaces.length, 7);
  const opened = await proj.validateEplabProject(sealed.project, { referenceLibraryLockedAt: manifest.generatedAt });
  assert.equal(opened.state.workspace, 'board');
  assert.equal(opened.state.board.viewMode, 'pcb');
  assert.equal(opened.state.board.supplyV, 3.3);
  assert.equal(opened.state.board.components.length, 4);

  // Legacy v6 6-workspace container (without multiphysics) must still open cleanly
  const v6 = JSON.parse(JSON.stringify(sealed.project));
  v6.workspaces = v6.workspaces.filter((w) => w.id !== 'multiphysics');
  v6.integrity.payloadSHA256 = await proj.sha256Hex(proj.canonicalJson(proj.sealPayloadOf(v6)));
  const openedV6 = await proj.validateEplabProject(v6, { referenceLibraryLockedAt: manifest.generatedAt });
  assert.equal(openedV6.state.board.components.length, 4);

  // Legacy v5 5-workspace container (without board or multiphysics) must still open cleanly
  const v5 = JSON.parse(JSON.stringify(sealed.project));
  v5.workspaces = v5.workspaces.filter((w) => w.id !== 'board' && w.id !== 'multiphysics');
  v5.session.workspace = 'silicon';
  v5.integrity.payloadSHA256 = await proj.sha256Hex(proj.canonicalJson(proj.sealPayloadOf(v5)));
  const openedV5 = await proj.validateEplabProject(v5, { referenceLibraryLockedAt: manifest.generatedAt });
  assert.equal(openedV5.state.board.components.length, 3);
});
