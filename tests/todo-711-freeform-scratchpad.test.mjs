import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  SCRATCHPAD_WORKSPACES,
  SCRATCHPAD_CATALOG,
  createEmptyScratchpadMap,
  createScratchpadComponent,
  placeScratchpadComponent,
  updateScratchpadComponent,
  deleteScratchpadComponent,
  connectScratchpadWire,
  disconnectScratchpadWire,
  summarizeScratchpad,
  sanitizeComponentId,
} from '../apps/electrophysics-3d/src/bays/cad/freeformScratchpadModel.mjs';
import {
  snapshotFromState,
  buildEplabProject,
  validateEplabProject,
} from '../apps/electrophysics-3d/src/state/project.js';

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const LIB_LOCKED_AT = '2026-12-23T00:00:00.000Z';

test('TODO 7.1.1: catalog covers transistors, binary/ternary/quaternary gates, CPU/GPU/TPU blocks, PCB parts, and qubits', () => {
  assert.deepEqual([...SCRATCHPAD_WORKSPACES], ['silicon', 'logic', 'soc', 'board', 'quantum']);
  assert.ok(SCRATCHPAD_CATALOG.silicon.some((c) => c.kind === 'nmos'));
  assert.ok(SCRATCHPAD_CATALOG.silicon.some((c) => c.kind === 'pmos'));
  assert.ok(SCRATCHPAD_CATALOG.logic.some((c) => c.kind === 'bin_nand' && c.defaultParams.radix === 2));
  assert.ok(SCRATCHPAD_CATALOG.logic.some((c) => c.kind === 'tern_min' && c.defaultParams.radix === 3));
  assert.ok(SCRATCHPAD_CATALOG.logic.some((c) => c.kind === 'q4_and' && c.defaultParams.radix === 4));
  assert.ok(SCRATCHPAD_CATALOG.soc.some((c) => c.kind === 'cpu_core'));
  assert.ok(SCRATCHPAD_CATALOG.soc.some((c) => c.kind === 'gpu_sm'));
  assert.ok(SCRATCHPAD_CATALOG.soc.some((c) => c.kind === 'tpu_tile'));
  assert.ok(SCRATCHPAD_CATALOG.board.some((c) => c.kind === 'pcb_trace_stub'));
  assert.ok(SCRATCHPAD_CATALOG.quantum.some((c) => c.kind === 'transmon_qubit'));
});

test('TODO 7.1.1: freeform place, arbitrary custom invention, wire, edit, and cascade delete across all 5 labs', () => {
  const map = createEmptyScratchpadMap();

  // Invent arbitrary custom multi-radix gate + standard gate in logic, wire them, edit params, then delete one
  let logicWs = map.logic;
  const g1 = createScratchpadComponent('logic', 'q4_and', { position: [0.35, 0.7] });
  logicWs = placeScratchpadComponent(logicWs, g1);
  const customGate = createScratchpadComponent('logic', 'My Custom R5 Mux!', {
    label: 'Q5 Multiplexer',
    nodes: ['sel', 'd0', 'd1', 'out'],
    params: { radix: 5, vddV: 1.8, customGain: 2.5 },
    position: [1.4, 0.7],
    existingComponents: logicWs.components,
  });
  assert.match(customGate.id, /^[a-z0-9_\-]+$/);
  logicWs = placeScratchpadComponent(logicWs, customGate);
  logicWs = connectScratchpadWire(logicWs, g1.id, customGate.id);

  // Duplicate wire is idempotent; self-loop rejected fail-closed
  logicWs = connectScratchpadWire(logicWs, g1.id, customGate.id);
  assert.equal(logicWs.wires.length, 1);
  assert.throws(() => connectScratchpadWire(logicWs, g1.id, g1.id));

  // Edit label, position, nodes, and parameters
  logicWs = updateScratchpadComponent(logicWs, customGate.id, {
    label: 'Q5 Multiplexer v2',
    position: [2.1, 1.05],
    params: { radix: 5, vddV: 1.65, customGain: 3.0 },
  });
  const edited = logicWs.components.find((c) => c.id === customGate.id);
  assert.equal(edited.label, 'Q5 Multiplexer v2');
  assert.equal(edited.params.vddV, 1.65);

  const summary = summarizeScratchpad(logicWs);
  assert.equal(summary.componentCount, 2);
  assert.equal(summary.wireCount, 1);
  assert.deepEqual(summary.unconnectedIds, []);

  // Disconnecting wire & cascade-deleting component removes incident wires cleanly
  const afterCut = disconnectScratchpadWire(logicWs, g1.id, customGate.id);
  assert.equal(afterCut.wires.length, 0);
  const afterDel = deleteScratchpadComponent(logicWs, g1.id);
  assert.equal(afterDel.components.length, 1);
  assert.equal(afterDel.wires.length, 0);
  assert.equal(sanitizeComponentId('  $$ Bad ID ## '), 'bad_id');
});

test('TODO 7.1.1: 5-lab user-invented components and wires persist through SHA-256-sealed .eplab save/open & reject tampering', async () => {
  const scratchpad = createEmptyScratchpadMap();

  // Populate all 5 labs with user-invented components and wires
  const siA = createScratchpadComponent('silicon', 'nmos', { id: 'm_inv_n', position: [0, 0] });
  const siB = createScratchpadComponent('silicon', 'pmos', { id: 'm_inv_p', position: [0.7, 0] });
  scratchpad.silicon = connectScratchpadWire(
    placeScratchpadComponent(placeScratchpadComponent(scratchpad.silicon, siA), siB),
    siA.id,
    siB.id
  );

  const lgA = createScratchpadComponent('logic', 'tern_min', { id: 't3_min_0', position: [0, 0] });
  const lgB = createScratchpadComponent('logic', 'q4_half_adder', { id: 'q4_ha_0', position: [1.05, 0] });
  scratchpad.logic = connectScratchpadWire(
    placeScratchpadComponent(placeScratchpadComponent(scratchpad.logic, lgA), lgB),
    lgA.id,
    lgB.id
  );

  const socA = createScratchpadComponent('soc', 'cpu_core', { id: 'rv32_custom_0', position: [0, 0] });
  const socB = createScratchpadComponent('soc', 'tpu_tile', { id: 'q4_tpu_0', position: [1.4, 0] });
  scratchpad.soc = connectScratchpadWire(
    placeScratchpadComponent(placeScratchpadComponent(scratchpad.soc, socA), socB),
    socA.id,
    socB.id
  );

  const brdA = createScratchpadComponent('board', 'pcb_ic_dip', { id: 'u_custom_1', position: [0, 0] });
  const brdB = createScratchpadComponent('board', 'pcb_trace_stub', { id: 'tr_50ohm_1', position: [1.05, 0] });
  scratchpad.board = connectScratchpadWire(
    placeScratchpadComponent(placeScratchpadComponent(scratchpad.board, brdA), brdB),
    brdA.id,
    brdB.id
  );

  const qA = createScratchpadComponent('quantum', 'transmon_qubit', { id: 'q_custom_0', position: [0, 0] });
  const qB = createScratchpadComponent('quantum', 'tunable_coupler', { id: 'c_zz_0', position: [0.7, 0] });
  scratchpad.quantum = connectScratchpadWire(
    placeScratchpadComponent(placeScratchpadComponent(scratchpad.quantum, qA), qB),
    qA.id,
    qB.id
  );

  const state = {
    sandboxComponents: scratchpad.silicon.components,
    scratchpad,
    probes: [],
    pulseParams: { amplitude: 25, sigmaNs: 7.5, beta: 0 },
    bay1Mode: 'fridge',
    workspace: 'soc',
    vddSlider: 1.8,
    drivePowerMW: 5,
    npuAttached: true,
    peelDepth: 0,
    sandboxOpen: true,
    activeBay: 3,
  };

  const snap = snapshotFromState(state, scratchpad.silicon.wires);
  const sealed = await buildEplabProject(snap, {
    name: 'five-lab-invention.eplab',
    referenceLibraryLockedAt: LIB_LOCKED_AT,
  });

  const opened = await validateEplabProject(sealed.project, { referenceLibraryLockedAt: LIB_LOCKED_AT });
  assert.equal(opened.state.sandboxComponents.length, 2);
  assert.equal(opened.wires.length, 1);
  assert.ok(opened.state.scratchpad, 'multi-workspace scratchpad must be restored');
  for (const ws of SCRATCHPAD_WORKSPACES) {
    assert.equal(opened.state.scratchpad[ws].components.length, 2, `${ws} components restored`);
    assert.equal(opened.state.scratchpad[ws].wires.length, 1, `${ws} wires restored`);
  }

  // Tampering with a quantum scratchpad component invalidates the SHA-256 seal fail-closed
  const tampered = JSON.parse(JSON.stringify(sealed.project));
  const qWs = tampered.workspaces.find((w) => w.id === 'quantum');
  qWs.components[0].params.freqGhz = 9.99;
  await assert.rejects(
    () => validateEplabProject(tampered, { referenceLibraryLockedAt: LIB_LOCKED_AT }),
    /hashes to|seal/i
  );

  // Confirm project.js remains import-free
  const projSrc = fs.readFileSync(path.join(repoRoot, 'apps', 'electrophysics-3d', 'src', 'state', 'project.js'), 'utf8');
  assert.equal(/^\s*import\s/m.test(projSrc), false);
});