import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  createUsbMcu4LayerPreset,
  createPlacedFootprint,
  ensurePcbUuids,
  renameFootprintRefdes,
  deriveNetMaxVoltageV,
  deriveNetVoltageEnvelope,
  createPcbManufactureRevisionGuard,
  computePcbRevisionHash,
} from '../apps/electrophysics-3d/src/bays/board/pcbLayoutModel.mjs';

const here = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(here, '..');
const projSrc = readFileSync(path.join(repoRoot, 'apps', 'electrophysics-3d', 'src', 'state', 'project.js'), 'utf8');
const P = await import('data:text/javascript;base64,' + Buffer.from(projSrc, 'utf8').toString('base64'));
const { snapshotFromState, buildEplabProject, validateEplabProject } = P;

const LIB_LOCK = '2026-12-12T00:00:00.000Z';

test('Wave 4B (3.1): unified .eplab snapshot persists & restores all studio configs, schematic positions, and PCB assembly', async () => {
  const pcb = ensurePcbUuids(createUsbMcu4LayerPreset());
  const mockState = {
    sandboxComponents: [],
    probes: [],
    pulseParams: { amplitude: 25, sigmaNs: 7.5, beta: 0 },
    bay1Mode: 'fridge',
    workspace: 'board',
    vddSlider: 3.3,
    drivePowerMW: 8,
    npuAttached: false,
    peelDepth: 0,
    sandboxOpen: false,
    activeBay: 4,
    logic: null,
    board: {
      viewMode: 'pcb',
      supplyV: 12.0,
      components: [{ id: 'r1', kind: 'resistor', label: 'R1', valueOhm: 470, pinA: 'top+', pinB: 'E10' }],
      jumpers: [],
      selectedProbeNet: 'col_top_10',
      pcbAssembly: pcb,
      workspaceSources: { arduinoSketch: 'void setup() { pinMode(13, OUTPUT); }\nvoid loop() {}' },
      schematicPositions: { r1: { x: 140, y: 80 } },
    },
    studioConfigs: {
      arduino: { boardProfile: 'pro_mini_3v3' },
      mixedSignal: {
        presetId: 'custom_rtl',
        driverKind: 'verilog_rtl',
        loadTopology: 'rl_inductive',
        pwmDuty: 96,
        rOhm: 220,
        cNf: 10,
        lUh: 470,
        vddV: 12,
        rThetaCW: 55,
        verilogSource: 'module inv(input a, output y); assign y = ~a; endmodule',
        rtlOutputPin: 'y',
      },
      tapeout: {
        flowMode: 'rtl2gds',
        cellKind: 'sky130_nand2',
        rtlPresetId: 'custom',
        verilogSource: 'module top(input a, input b, output y); assign y = ~(a & b); endmodule',
        clockPeriodPs: 420,
        wNNm: 500,
        wPNm: 1000,
      },
      chip: {
        tab: 'tpu',
        cpuProg: 'cbinary',
        cpuMaxCycles: '512',
        gpuLanes: '128',
        gpuWarpWidth: '32',
        gpuSeed: '99',
        gpuDivMod: '4',
        tpuMode: 'q4',
        tpuM: '32',
        tpuN: '32',
        tpuK: '16',
        tpuGridP: '8',
        nocArch: 'unified',
        nocDim: '64',
        dvfsTempC: '72',
      },
      quantum: {
        tab: 'qasm',
        modality: 'mzi',
        qasmPreset: 'custom',
        qasmSource: 'OPENQASM 2.0;\nqreg q[2];\nh q[0];\ncx q[0],q[1];\n',
        qasmSeed: 42,
        qasmFidelity: 0.995,
        hybridProgram: 'ghz',
        hybridQubits: 3,
        hybridClockMhz: 600,
        hybridDriveUw: 1.5,
        hybridSeed: 3,
        qecDistance: 7,
        qecFrameQubits: 500,
        qecDecoder: 'union_find',
        qecP: 0.015,
        qecTrials: 128,
        qecSeed: 11,
        mpsQubits: 24,
        mpsChiMax: 8,
        mpsCircuit: 'random',
        mpsLayers: 4,
        mpsSeed: 19,
      },
      coInventor: {
        domain: 'soc',
        seed: 777,
        spsaIterations: 24,
        nmIterations: 50,
        evalBudget: 300,
        initialParams: [0.4, 0.7, 0.2],
      },
    },
  };

  const snap = snapshotFromState(mockState, []);
  const sealed = await buildEplabProject(snap, {
    name: 'full-invention-roundtrip',
    referenceLibraryLockedAt: LIB_LOCK,
  });

  const restored = await validateEplabProject(JSON.parse(sealed.bytes), { referenceLibraryLockedAt: LIB_LOCK });
  assert.deepEqual(restored.state.board.schematicPositions, { r1: { x: 140, y: 80 } });
  assert.equal(restored.state.studioConfigs.arduino.boardProfile, 'pro_mini_3v3');
  assert.equal(restored.state.studioConfigs.mixedSignal.verilogSource, mockState.studioConfigs.mixedSignal.verilogSource);
  assert.equal(restored.state.studioConfigs.tapeout.clockPeriodPs, 420);
  assert.equal(restored.state.studioConfigs.chip.tpuMode, 'q4');
  assert.equal(restored.state.studioConfigs.quantum.qasmSource, mockState.studioConfigs.quantum.qasmSource);
  assert.deepEqual(restored.state.studioConfigs.coInventor.initialParams, [0.4, 0.7, 0.2]);

  // Fail-closed validation: corrupt schematicPositions must be refused
  const bad = JSON.parse(sealed.bytes);
  const boardWs = bad.workspaces.find((w) => w.id === 'board');
  boardWs.boardCircuit.schematicPositions = { r1: { x: 'NaN', y: 10 } };
  await assert.rejects(
    validateEplabProject(bad, { referenceLibraryLockedAt: LIB_LOCK }),
    /schematicPositions/,
  );
});

test('Wave 4B (3.4): immutable CAD UUIDs survive refdes rename and refuse refdes collisions fail-closed', () => {
  const fp1 = createPlacedFootprint({ refdes: 'R1', value: '1k', mpn: 'M1', pkg: 'Smd0805', xMm: 10, yMm: 10 });
  const fp2 = createPlacedFootprint({ refdes: 'R2', value: '1k', mpn: 'M1', pkg: 'Smd0805', xMm: 20, yMm: 10 });
  assert.ok(fp1.uuid && fp2.uuid && fp1.uuid !== fp2.uuid);

  const renamed = renameFootprintRefdes([fp1, fp2], fp2.uuid, 'R10');
  assert.equal(renamed[1].uuid, fp2.uuid);
  assert.equal(renamed[1].refdes, 'R10');

  assert.throws(() => renameFootprintRefdes([fp1, fp2], fp2.uuid, 'R1'), /collision/i);
  assert.throws(() => renameFootprintRefdes([fp1, fp2], fp2.uuid, '   '), /empty/i);
});

test('Wave 4B (3.3): PCB trace voltage derives worst-case envelope from live simulation spikes & flags >60V overvoltage', () => {
  const asm = createUsbMcu4LayerPreset();
  assert.equal(deriveNetMaxVoltageV('GND', asm, 24.0, { GND: 0, SW_NODE: 18.5 }), 0.0);

  const spikeEnv = deriveNetVoltageEnvelope('SW_NODE', asm, 5.0, { SW_NODE: 18.5 });
  assert.equal(spikeEnv.maxVoltageV, 18.5);
  assert.equal(spikeEnv.source, 'simulation');
  assert.equal(spikeEnv.unsupportedOvervoltage, false);

  const hvEnv = deriveNetVoltageEnvelope('HV_BUS', asm, 5.0, { HV_BUS: -85.0 });
  assert.equal(hvEnv.maxVoltageV, 85.0);
  assert.equal(hvEnv.unsupportedOvervoltage, true);
});

test('Wave 4B (3.2 adversarial): out-of-order async DRC & failed recalculation can never export a stale manufacturing ZIP', () => {
  const revA = ensurePcbUuids(createUsbMcu4LayerPreset());
  const guard = createPcbManufactureRevisionGuard(revA);

  // Step 1: Board rev A passes DRC and caches ZIP A
  const reqA1 = guard.beginRequest(revA);
  const commitA1 = guard.commitResult(reqA1.reqId, reqA1.targetRevision, {
    signoffPass: true,
    zipBase64: 'UEsDBAoAAAAAA==',
  });
  assert.equal(commitA1.accepted, true);
  assert.equal(guard.canExportZip(revA), true);

  // Start a slow duplicate request on rev A before edit
  const slowReqA = guard.beginRequest(revA);

  // Step 2: User modifies board -> rev B (invalidates cached ZIP A immediately)
  const revB = {
    ...revA,
    footprints: revA.footprints.map((fp, i) => (i === 0 ? { ...fp, x_mm: fp.x_mm + 5.0 } : fp)),
  };
  assert.notEqual(computePcbRevisionHash(revA), computePcbRevisionHash(revB));
  guard.onBoardMutated(revB);
  assert.equal(guard.canExportZip(revB), false);

  // Step 3: Rev B calculation fails/is refused, AND slow rev A response returns out of order
  const reqB = guard.beginRequest(revB);
  guard.recordFailure(reqB.reqId, reqB.targetRevision);
  const lateCommitA = guard.commitResult(slowReqA.reqId, slowReqA.targetRevision, {
    signoffPass: true,
    zipBase64: 'UEsDBAoAAAAAA==',
  });

  // Step 4 & 5: Obsolete rev A result is rejected; rev B export remains blocked fail-closed
  assert.equal(lateCommitA.accepted, false);
  assert.equal(guard.getCachedFab(), null);
  assert.equal(guard.canExportZip(revB), false);
});