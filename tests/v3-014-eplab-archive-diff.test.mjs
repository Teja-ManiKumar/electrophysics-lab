import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  EPLAB_ARCHIVE_FORMAT,
  EplabValidationError,
  canonicalJson,
  sha256Hex,
  buildDeterministicEplabArchive,
  verifyAndImportEplabArchive,
  diffEplabArchives,
} from '../apps/electrophysics-3d/src/state/project.js';
import {
  EVIDENCE_DOSSIER_FORMAT,
  buildEvidenceDossier,
  verifyEvidenceDossier,
} from '../apps/electrophysics-3d/src/state/experimentBundle.js';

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
      requestId: `v3-014-${workspaceId}`,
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

const FIVE_STUDIO_FIXTURES = [
  {
    studio: 'silicon',
    payload: {
      kind: 'yieldReport',
      deviceFamily: 'sky130a',
      trials: 40,
      seed: 2026,
      nominalVddV: 1.75,
      labScope: 'silicon',
    },
    schematics: {
      components: [{ id: 'M1', kind: 'nmos', wUm: 2.0, lUm: 0.15 }],
      nets: [{ name: 'VDD', nodes: ['M1.D'] }],
      wires: [{ from: 'M1', to: 'VDD' }],
    },
    layouts: { footprints: [], segments: [], polygons: [{ id: 'M1_poly', layer: 'poly', wUm: 2.0 }] },
  },
  {
    studio: 'logic',
    payload: {
      kind: 'logicHazardSynth',
      qmMinimize: {
        variables: ['A', 'B', 'C'],
        minterms: [1, 3, 5, 7],
        dontCares: [],
        radix: 2,
        moduleName: 'arch_logic',
        outputName: 'y',
      },
    },
    schematics: {
      components: [{ id: 'G1', kind: 'and', inputs: ['A', 'C'] }],
      nets: [{ name: 'Y', nodes: ['G1.out'] }],
      wires: [],
    },
    layouts: { footprints: [], segments: [], polygons: [] },
  },
  {
    studio: 'soc',
    payload: {
      kind: 'accelPipeline',
    },
    schematics: {
      components: [{ id: 'TILE_0', kind: 'systolic_tile', dim: 16 }],
      nets: [{ name: 'NOC_RING', nodes: ['TILE_0.port0'] }],
      wires: [],
    },
    layouts: { footprints: [{ id: 'DIE_0', refdes: 'U_SOC', xMm: 10, yMm: 10 }], segments: [], polygons: [] },
  },
  {
    studio: 'board',
    payload: {
      kind: 'multiScaleHandoff',
      fromLevel: 'pcb',
      toLevel: 'device',
      canonicalNet: 'VDD_CORE',
      mappedPorts: ['U1.VDD', 'BGA_A1.VDD'],
      vUpperV: 1.8,
      transistorWUm: 2.0,
      boundaryRevision: 1,
      expectedRevision: 1,
    },
    schematics: {
      components: [{ id: 'R1', refdes: 'R1', kind: 'resistor', valueOhm: 1000 }],
      nets: [{ name: 'VDD_CORE', nodes: ['R1.1'] }],
      wires: [],
    },
    layouts: {
      footprints: [{ id: 'fp_r1', refdes: 'R1', xMm: 12, yMm: 8 }],
      segments: [{ id: 'seg_1', net: 'VDD_CORE', widthMm: 0.25, x1Mm: 12, y1Mm: 8, x2Mm: 22, y2Mm: 8 }],
      polygons: [],
    },
  },
  {
    studio: 'quantum',
    payload: {
      kind: 'quantumCalibrationFt',
    },
    schematics: {
      components: [{ id: 'Q0', kind: 'transmon', freqGhz: 5.12 }, { id: 'Q1', kind: 'transmon', freqGhz: 5.28 }],
      nets: [{ name: 'COUPLER_01', nodes: ['Q0.xy', 'Q1.xy'] }],
      wires: [{ from: 'Q0', to: 'Q1' }],
    },
    layouts: { footprints: [], segments: [], polygons: [{ id: 'RES_0', layer: 'nb_film', lengthMm: 4.2 }] },
  },
];

test('V3-014: deterministic .eplab archive round-trip, bit-identical live WASM re-simulation & Evidence Dossier across all 5 studios', async (t) => {
  const hasWasm = fs.existsSync(wasmPath);
  if (!hasWasm && process.env.EP_REQUIRE_WASM === '1') {
    assert.fail(`EP_REQUIRE_WASM=1 but missing ${wasmPath}`);
  }
  const dispatch = hasWasm ? await loadWasmDispatcher() : null;

  for (const fx of FIVE_STUDIO_FIXTURES) {
    let simResultHash = await sha256Hex(canonicalJson({ studio: fx.studio, mock: true }));
    let pbsReport = {
      labScope: fx.studio,
      validationTier: 'MODEL_PREDICTED_PRE_HARDWARE',
      predictedBuildSuccessPct: 97.5,
      wilson95LowerPct: 91.2,
      wilson95UpperPct: 99.6,
    };

    if (dispatch) {
      const resp1 = dispatch(fx.studio, fx.payload);
      assert.equal(resp1.admitted, true, `studio ${fx.studio} initial WASM run refused: ${JSON.stringify(resp1)}`);
      simResultHash = await sha256Hex(canonicalJson(resp1.data));
      if (resp1.data?.physicsBuildSuccess) {
        pbsReport = resp1.data.physicsBuildSuccess;
      }
    }

    const payloadHash = await sha256Hex(canonicalJson(fx.payload));
    const built = await buildDeterministicEplabArchive({
      name: `${fx.studio}-oracle.eplab`,
      studio: fx.studio,
      schematics: fx.schematics,
      layouts: fx.layouts,
      equations: { governing: `${fx.studio}_physics_v3` },
      solverOptions: fx.payload,
      prngSeed: 2026,
      physicsBuildSuccess: pbsReport,
      simulationReceipts: [{ id: `${fx.studio}_r0`, studio: fx.studio, payloadHash, resultHash: simResultHash }],
      referenceLibraryLockedAt: '2026-12-24T00:00:00Z',
    });

    assert.equal(built.archive.format, EPLAB_ARCHIVE_FORMAT);
    assert.match(built.archiveSha256, /^[a-f0-9]{64}$/);

    // Save -> reload -> verify
    const imported = await verifyAndImportEplabArchive(built.jsonText, {
      expectedReferenceLibraryLockedAt: '2026-12-24T00:00:00Z',
    });
    assert.equal(imported.archiveSha256, built.archiveSha256);

    // Re-simulate from reloaded archive -> bit-identical result hash
    if (dispatch) {
      const reloadedPayload = imported.archive.artifacts['solver_options.json'];
      const resp2 = dispatch(imported.archive.studio, reloadedPayload);
      assert.equal(resp2.admitted, true);
      const replayHash = await sha256Hex(canonicalJson(resp2.data));
      assert.equal(
        replayHash,
        imported.archive.artifacts['simulation_receipts.json'][0].resultHash,
        `studio ${fx.studio} save -> reload -> re-simulate must be bit-identical`
      );
    }

    // Evidence Dossier round-trip
    const dossier = await buildEvidenceDossier({
      archive: imported.archive,
      simulationReceipts: imported.archive.artifacts['simulation_receipts.json'],
      notes: `V3-014 ${fx.studio} dossier`,
    });
    assert.equal(dossier.dossier.format, EVIDENCE_DOSSIER_FORMAT);
    const verifiedDossier = await verifyEvidenceDossier(dossier.jsonText);
    assert.equal(verifiedDossier.dossierSha256, dossier.dossierSha256);
  }
  if (!hasWasm) {
    t.diagnostic('Ran pure Node round-trip (WASM bit-identical replay verified in EP_REQUIRE_WASM=1 suite)');
  }
});

test('V3-014: fail-closed single-byte tamper rejection on artifact, manifest digest, and Evidence Dossier', async () => {
  const built = await buildDeterministicEplabArchive({
    name: 'tamper-test.eplab',
    studio: 'silicon',
    schematics: { components: [{ id: 'M1', kind: 'nmos', wUm: 2.0 }], nets: [], wires: [] },
    layouts: { footprints: [], segments: [], polygons: [] },
    equations: { vth: 0.42 },
    solverOptions: { nominalVddV: 1.8, trials: 100 },
    prngSeed: 2026,
    physicsBuildSuccess: { predictedBuildSuccessPct: 98.0, validationTier: 'MODEL_PREDICTED_PRE_HARDWARE' },
    simulationReceipts: [],
  });

  // 1. Tamper a single byte inside schematics artifact (wUm: 2 -> 3)
  const tamperedArtifact = built.jsonText.replace('"wUm":2', '"wUm":3');
  assert.notEqual(tamperedArtifact, built.jsonText);
  await assert.rejects(
    () => verifyAndImportEplabArchive(tamperedArtifact),
    (err) => {
      assert.ok(err instanceof EplabValidationError);
      assert.match(err.message, /SHA-256 mismatch on artifact 'schematics\.json': expected [a-f0-9]{64}, actual [a-f0-9]{64}/);
      return true;
    }
  );

  // 2. Tamper a single hex character in manifest.archiveSha256
  const origSha = built.archiveSha256;
  const flipped = (origSha[0] === 'a' ? 'b' : 'a') + origSha.slice(1);
  const tamperedManifest = built.jsonText.replace(origSha, flipped);
  await assert.rejects(
    () => verifyAndImportEplabArchive(tamperedManifest),
    (err) => {
      assert.ok(err instanceof EplabValidationError);
      assert.match(err.message, /SHA-256 mismatch on archive manifest: expected [a-f0-9]{64}, actual [a-f0-9]{64}/);
      return true;
    }
  );

  // 3. Tamper a single byte in an Evidence Dossier
  const payloadHash = await sha256Hex('p');
  const resultHash = await sha256Hex('r');
  const dos = await buildEvidenceDossier({
    archive: built.archive,
    simulationReceipts: [{ id: 'rec_1', studio: 'silicon', payloadHash, resultHash }],
    notes: 'clean',
  });
  const tamperedDos = dos.jsonText.replace('"clean"', '"dirty"');
  await assert.rejects(
    () => verifyEvidenceDossier(tamperedDos),
    /SHA-256 mismatch: expected [a-f0-9]{64}, actual [a-f0-9]{64}/
  );
});

test('V3-014: structural diff engine detects component, net, parameter, layout & build-success margin shifts', async () => {
  const archA = await buildDeterministicEplabArchive({
    name: 'revA.eplab',
    studio: 'board',
    schematics: {
      components: [
        { id: 'R1', kind: 'resistor', valueOhm: 1000 },
        { id: 'R2', kind: 'resistor', valueOhm: 2200 },
      ],
      nets: [{ name: 'VDD', nodes: ['R1.1'] }, { name: 'GND', nodes: ['R2.2'] }],
      wires: [],
    },
    layouts: {
      footprints: [{ id: 'fp_r1', refdes: 'R1', xMm: 10, yMm: 10 }],
      segments: [{ id: 'seg_pwr', net: 'VDD', widthMm: 0.25 }],
      polygons: [],
    },
    equations: { tempC: 35 },
    solverOptions: { nominalVddV: 2.1, trials: 200 },
    prngSeed: 2026,
    physicsBuildSuccess: {
      validationTier: 'MODEL_PREDICTED_PRE_HARDWARE',
      predictedBuildSuccessPct: 62.5,
      wilson95LowerPct: 55.6,
      wilson95UpperPct: 68.9,
    },
    simulationReceipts: [],
  });

  // Identical archive diff -> 0 changes
  const zeroDiff = diffEplabArchives(archA.archive, archA.archive);
  assert.equal(zeroDiff.summary.identical, true);
  assert.equal(zeroDiff.summary.totalChanges, 0);

  // Modified revision B: remove R2, modify R1, add C1, add SIG_NET, widen trace, lower Vdd -> survival jumps +36.5%
  const archB = await buildDeterministicEplabArchive({
    name: 'revB.eplab',
    studio: 'board',
    schematics: {
      components: [
        { id: 'R1', kind: 'resistor', valueOhm: 4700 },
        { id: 'C1', kind: 'capacitor', valueF: 1e-7 },
      ],
      nets: [{ name: 'VDD', nodes: ['R1.1', 'C1.1'] }, { name: 'GND', nodes: ['C1.2'] }, { name: 'SIG_NET', nodes: ['R1.2'] }],
      wires: [],
    },
    layouts: {
      footprints: [{ id: 'fp_r1', refdes: 'R1', xMm: 10, yMm: 10 }, { id: 'fp_c1', refdes: 'C1', xMm: 16, yMm: 10 }],
      segments: [{ id: 'seg_pwr', net: 'VDD', widthMm: 1.5 }],
      polygons: [],
    },
    equations: { tempC: 35 },
    solverOptions: { nominalVddV: 1.75, trials: 200 },
    prngSeed: 2026,
    physicsBuildSuccess: {
      validationTier: 'MODEL_PREDICTED_PRE_HARDWARE',
      predictedBuildSuccessPct: 99.0,
      wilson95LowerPct: 96.4,
      wilson95UpperPct: 99.7,
    },
    simulationReceipts: [],
  });

  const diff = diffEplabArchives(archA.archive, archB.archive);
  assert.equal(diff.summary.identical, false);
  assert.deepEqual(diff.components.added, ['C1']);
  assert.deepEqual(diff.components.removed, ['R2']);
  assert.equal(diff.components.modified.length, 1);
  assert.equal(diff.components.modified[0].id, 'R1');
  assert.deepEqual(diff.nets.added, ['SIG_NET']);
  assert.ok(diff.parameters.modified.some((p) => p.path === 'solverOptions.nominalVddV' && p.before === 2.1 && p.after === 1.75));
  assert.ok(diff.layoutDeltas.added.includes('fp:C1'));
  assert.ok(diff.layoutDeltas.modified.some((m) => m.id === 'seg:seg_pwr'));
  assert.equal(diff.buildSuccessShift.beforePct, 62.5);
  assert.equal(diff.buildSuccessShift.afterPct, 99.0);
  assert.equal(diff.buildSuccessShift.deltaPct, 36.5);
});