import test from 'node:test';
import assert from 'node:assert/strict';
import {
  SCALE_LEVELS,
  createInitialDrilldownState,
  getScaleDescriptor,
  transitionScaleLevel,
  stepScaleDown,
  stepScaleUp,
  computeNetlistContinuity,
  resolveLevelFromWorkspace,
} from '../apps/electrophysics-3d/src/bays/cad/multiScaleDrilldownModel.mjs';
import {
  createEmptyScratchpadMap,
  createScratchpadComponent,
  placeScratchpadComponent,
} from '../apps/electrophysics-3d/src/bays/cad/freeformScratchpadModel.mjs';

test('TODO 7.1.2: traverses full 5-level hierarchy (Full System -> PCB -> Package -> Silicon Die -> Transistor) with monotonic camera zoom and solver handoff', () => {
  assert.deepEqual([...SCALE_LEVELS], ['system', 'pcb', 'package', 'die', 'device']);

  let cur = createInitialDrilldownState({
    level: 'system',
    branch: 'silicon',
    deviceTrack: 'transistor',
    activeNetId: 'VDD_CORE',
    railVoltageV: 1.85,
    junctionTempC: 68.5,
  });

  const visitedLevels = [cur.level];
  const visitedSolvers = [cur.activeSolver];
  const visitedWorkspaces = [getScaleDescriptor(cur.level, cur).workspace];

  for (let i = 0; i < 4; i++) {
    const res = stepScaleDown(cur, { railVoltageV: cur.railVoltageV, junctionTempC: cur.junctionTempC });
    assert.equal(res.solverHandoff.continuityPreserved, true);
    assert.equal(res.solverHandoff.boundaryConditions.vddV, 1.85);
    assert.equal(res.solverHandoff.boundaryConditions.junctionTempC, 68.5);
    assert.ok(res.solverHandoff.boundaryConditions.ports.length >= 1);
    assert.match(res.solverHandoff.continuitySeal, /^[a-f0-9]{8}$/);
    cur = res.state;
    visitedLevels.push(cur.level);
    visitedSolvers.push(cur.activeSolver);
    visitedWorkspaces.push(res.descriptor.workspace);
  }

  assert.deepEqual(visitedLevels, ['system', 'pcb', 'package', 'die', 'device']);
  assert.deepEqual(visitedWorkspaces, ['board', 'board', 'soc', 'silicon', 'silicon']);
  assert.equal(new Set(visitedSolvers).size, 5, 'each scale level must hand off to its distinct domain solver');
  assert.equal(cur.handoffHistory.length, 4);

  // Stepping back up returns cleanly to system with preserved canonical net
  for (let i = 0; i < 4; i++) {
    cur = stepScaleUp(cur).state;
  }
  assert.equal(cur.level, 'system');
  assert.equal(cur.activeNetId, 'VDD_CORE');
});

test('TODO 7.1.2: supports QPU branch and Gate device track while binding live user scratchpad nodes across scales', () => {
  const scratchpad = createEmptyScratchpadMap();
  const q0 = createScratchpadComponent('quantum', 'transmon_qubit', { id: 'q_user_0', position: [0, 0] });
  scratchpad.quantum = placeScratchpadComponent(scratchpad.quantum, q0);

  const init = createInitialDrilldownState({
    level: 'package',
    branch: 'quantum',
    deviceTrack: 'gate',
    activeNetId: 'Q0_XY',
    railVoltageV: 1.8,
    junctionTempC: -273.135,
  });

  const toQpu = transitionScaleLevel(init, 'die', { branch: 'quantum', scratchpad });
  assert.equal(toQpu.descriptor.workspace, 'quantum');
  assert.equal(toQpu.descriptor.solver, 'ep-quantum/lindblad-cryo');
  assert.ok(
    toQpu.solverHandoff.boundaryConditions.ports.includes('quantum:q_user_0.xy_drive'),
    'user-placed transmon xy_drive node must bind into cross-scale continuity ports'
  );

  const toGate = transitionScaleLevel(toQpu.state, 'device', { deviceTrack: 'gate', scratchpad });
  assert.equal(toGate.descriptor.workspace, 'logic');
  assert.equal(toGate.descriptor.solver, 'ep-logic/multi-radix-sta');
  assert.equal(toGate.solverHandoff.continuityPreserved, true);
});

test('TODO 7.1.2: deterministic continuity seal and fail-closed rejection on unknown scale levels', () => {
  const c1 = computeNetlistContinuity('SPI_CLK', 'pcb', 'device', 1.8, 45.0);
  const c2 = computeNetlistContinuity('SPI_CLK', 'pcb', 'device', 1.8, 45.0);
  assert.equal(c1.continuitySeal, c2.continuitySeal);
  assert.equal(c1.fromNet, 'SPI_CLK');
  assert.equal(c1.mappedNet, 'gate');

  const init = createInitialDrilldownState({ level: 'pcb' });
  assert.throws(() => transitionScaleLevel(init, 'invalid_scale'), /unknown target level/i);
  assert.equal(resolveLevelFromWorkspace('board', { boardViewMode: 'pcb' }), 'pcb');
  assert.equal(resolveLevelFromWorkspace('board', { boardViewMode: 'breadboard' }), 'system');
  assert.equal(resolveLevelFromWorkspace('silicon', { siliconViewMode: 'q4-stack' }), 'device');
  assert.equal(resolveLevelFromWorkspace('silicon', { siliconViewMode: 'wafer' }), 'die');
});