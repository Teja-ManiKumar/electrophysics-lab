import test from 'node:test';
import assert from 'node:assert/strict';
import {
  computeMstRatsnest,
  detectCopperShortCircuits,
  diffSchematicAndPcb,
  applyForwardAnnotation,
  applyBackwardAnnotation,
  syncSiliconMaskFromSchematic,
} from '../apps/electrophysics-3d/src/bays/board/schematicSync.js';

test('V3-011: round-trip add resistor/net in schematic -> forward annotate -> MST ratsnest + 3D mesh diff -> route trace -> ERC=0', () => {
  const schematic = {
    components: [
      { id: 'r1', refdes: 'R1', kind: 'resistor', pins: [{ pin: '1', net: 'VDD' }, { pin: '2', net: 'SIG_OUT' }] },
      { id: 'r2', refdes: 'R2', kind: 'resistor', pins: [{ pin: '1', net: 'SIG_OUT' }, { pin: '2', net: 'GND' }] },
    ],
  };

  // Start with R1 placed on PCB; R2 newly added in schematic
  const initialAssembly = {
    board: { name: 'sync_test', width_mm: 50, height_mm: 40, segments: [], vias: [] },
    footprints: [
      {
        id: 'fp_r1',
        refdes: 'R1',
        package: '0603',
        xMm: 8,
        yMm: 8,
        rotationDeg: 0,
        layer: 'FCu',
        pads: [
          { name: '1', localXMm: -0.8, localYMm: 0, net: 'VDD' },
          { name: '2', localXMm: 0.8, localYMm: 0, net: 'SIG_OUT' },
        ],
      },
    ],
    pours: [],
  };

  const preDiff = diffSchematicAndPcb(schematic, initialAssembly);
  assert.equal(preDiff.ercClean, false);
  assert.equal(preDiff.missingFootprints.length, 1);
  assert.equal(preDiff.missingFootprints[0].refdes, 'R2');

  // Forward annotate adds R2 footprint + emits 3D mesh creation op + computes 1 MST airwire for SIG_OUT
  const fwd = applyForwardAnnotation(schematic, initialAssembly);
  assert.deepEqual(fwd.meshOperations.addedIds, ['R2']);
  assert.equal(fwd.diff.missingFootprints.length, 0);
  assert.equal(fwd.diff.ratsnest.unroutedCount, 1);
  const airwire = fwd.diff.ratsnest.airwires[0];
  assert.equal(airwire.net, 'SIG_OUT');
  assert.ok(airwire.lengthMm > 1.0);

  // Route copper trace connecting R1.2 -> R2.1 on FCu
  fwd.assembly.board.segments.push({
    id: 'seg_sig_out',
    net: 'SIG_OUT',
    layer: 'FCu',
    x1_mm: airwire.x1Mm,
    y1_mm: airwire.y1Mm,
    x2_mm: airwire.x2Mm,
    y2_mm: airwire.y2Mm,
    width_mm: 0.25,
  });

  const finalDiff = diffSchematicAndPcb(schematic, fwd.assembly);
  assert.equal(finalDiff.ratsnest.unroutedCount, 0);
  assert.equal(finalDiff.ercErrorCount, 0);
  assert.equal(finalDiff.ercClean, true);
});

test('V3-011: fail-closed negative controls — orphaned footprint, renamed net, copper short-circuit overlap & backward annotation', () => {
  const schematic = {
    components: [
      { id: 'r1', refdes: 'R1', kind: 'resistor', pins: [{ pin: '1', net: 'VDD_NEW' }, { pin: '2', net: 'GND' }] },
    ],
  };

  const faultyAssembly = {
    board: {
      name: 'faulty_pcb',
      width_mm: 50,
      height_mm: 40,
      segments: [
        { id: 'seg_a', net: 'NET_A', layer: 'FCu', x1_mm: 10, y1_mm: 10, x2_mm: 20, y2_mm: 20, width_mm: 0.3 },
        { id: 'seg_b', net: 'NET_B', layer: 'FCu', x1_mm: 10, y1_mm: 20, x2_mm: 20, y2_mm: 10, width_mm: 0.3 },
      ],
      vias: [],
    },
    footprints: [
      {
        id: 'fp_r1',
        refdes: 'R1',
        xMm: 8,
        yMm: 8,
        rotationDeg: 0,
        layer: 'FCu',
        pads: [
          { name: '1', localXMm: -0.8, localYMm: 0, net: 'VDD_OLD' },
          { name: '2', localXMm: 0.8, localYMm: 0, net: 'GND' },
        ],
      },
      {
        id: 'fp_orphan',
        refdes: 'U99',
        xMm: 25,
        yMm: 25,
        rotationDeg: 0,
        layer: 'FCu',
        pads: [{ name: '1', localXMm: 0, localYMm: 0, net: 'ORPHAN_NET' }],
      },
    ],
    pours: [],
  };

  const diff = diffSchematicAndPcb(schematic, faultyAssembly);
  assert.equal(diff.ercClean, false);
  assert.equal(diff.orphanedFootprints.length, 1);
  assert.equal(diff.orphanedFootprints[0].code, 'ORPHANED_FOOTPRINT');
  assert.equal(diff.orphanedFootprints[0].refdes, 'U99');
  assert.equal(diff.renamedNets.length, 1);
  assert.equal(diff.renamedNets[0].code, 'RENAMED_NET');
  assert.equal(diff.shortCircuits.length, 1);
  assert.equal(diff.shortCircuits[0].code, 'SHORT_CIRCUIT_OVERLAP');

  const shorts = detectCopperShortCircuits(faultyAssembly);
  assert.equal(shorts.length, 1);

  // Backward annotation updates R1.1 net and reports orphan U99 explicitly
  const back = applyBackwardAnnotation(faultyAssembly, schematic);
  assert.equal(back.netUpdates.length, 1);
  assert.equal(back.schematic.components[0].pins[0].net, 'VDD_OLD');
  assert.deepEqual(back.orphanedFootprints, ['U99']);

  // Ratsnest MST on 3 pads of a single net produces exactly 2 airwires
  const tri = computeMstRatsnest({
    board: { segments: [], vias: [] },
    footprints: [
      { refdes: 'A', xMm: 0, yMm: 0, pads: [{ name: '1', localXMm: 0, localYMm: 0, net: 'BUS' }] },
      { refdes: 'B', xMm: 5, yMm: 0, pads: [{ name: '1', localXMm: 0, localYMm: 0, net: 'BUS' }] },
      { refdes: 'C', xMm: 5, yMm: 4, pads: [{ name: '1', localXMm: 0, localYMm: 0, net: 'BUS' }] },
    ],
  });
  assert.equal(tri.unroutedCount, 2);
});

test('V3-011: Silicon Transistor Schematic -> Mask Polygons -> 3D Die mesh binding & short-circuit overlap detection', () => {
  const clean = syncSiliconMaskFromSchematic(
    [
      { id: 'm_n0', kind: 'nmos', position: [0, 0], nodes: ['gate', 'out', 'gnd'], params: { W_um: 1.0, L_um: 0.15 } },
      { id: 'm_p0', kind: 'pmos', position: [1.0, 0], nodes: ['gate', 'out', 'vdd'], params: { W_um: 2.0, L_um: 0.15 } },
    ],
    [{ from: 'm_n0', to: 'm_p0' }]
  );
  assert.equal(clean.clean, true);
  assert.ok(clean.polygons.some((p) => p.layer === 'nwell' && p.meshName === 'sandbox-m_p0'));
  assert.ok(clean.polygons.some((p) => p.layer === 'poly' && p.meshName === 'sandbox-m_n0'));

  // Overlapping devices on distinct drain nets trigger MASK_SHORT_CIRCUIT fail-closed
  const shorted = syncSiliconMaskFromSchematic([
    { id: 'm_a', kind: 'nmos', position: [0, 0], nodes: ['g1', 'net_a', 'gnd'], params: { W_um: 2.0, L_um: 0.15 } },
    { id: 'm_b', kind: 'nmos', position: [0.05, 0], nodes: ['g2', 'net_b', 'gnd'], params: { W_um: 2.0, L_um: 0.15 } },
  ]);
  assert.equal(shorted.clean, false);
  assert.ok(shorted.shorts.some((s) => s.code === 'MASK_SHORT_CIRCUIT'));
});