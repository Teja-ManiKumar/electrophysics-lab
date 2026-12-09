import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync as _readSync } from 'node:fs';
const _syncSrc = _readSync(
  new URL('../apps/electrophysics-3d/src/bays/board/schematicSync.ts', import.meta.url),
  'utf8',
);
const {
  UNO_HEADER_PINS,
  buildCanonicalBoardNetlist,
  holeCoordsMm,
  isUnoPin,
  tieStripForHole,
} = await import(`data:text/javascript;base64,${Buffer.from(_syncSrc, 'utf8').toString('base64')}`);
import {
  buildBoardAndUnoSnapPoints,
  findNearestBreadboardHole,
} from '../apps/electrophysics-3d/src/bays/board/boardSnap.mjs';

test('v7.0 M2: Arduino Uno R3 exposes 24 canonical header pins and ties 5V/GND to board power rails', () => {
  assert.equal(UNO_HEADER_PINS.length, 24);
  assert.equal(isUnoPin('UNO_D13'), true);
  assert.equal(isUnoPin('E14'), false);
  assert.equal(tieStripForHole('UNO_5V'), 'rail_top+');
  assert.equal(tieStripForHole('UNO_GND'), 'rail_top-');
  assert.equal(tieStripForHole('UNO_D13'), 'uno_d13');

  const d13 = holeCoordsMm('UNO_D13');
  assert.equal(d13.isUno, true);
  assert.ok(Number.isFinite(d13.x) && Number.isFinite(d13.z));
});

test('v7.0 M2: buildBoardAndUnoSnapPoints emits 424 total sockets and snaps accurately to Uno headers', () => {
  const pts = buildBoardAndUnoSnapPoints(holeCoordsMm, UNO_HEADER_PINS, 0.085);
  assert.equal(pts.length, 424);

  const d13 = holeCoordsMm('UNO_D13');
  const hit = findNearestBreadboardHole(d13.x * 0.085 + 0.02, d13.z * 0.085 - 0.01, pts, 0.24);
  assert.equal(hit?.holeId, 'UNO_D13');
});

test('v7.0 M2: wiring UNO_5V and UNO_GND to a breadboard resistor builds a valid closed netlist', () => {
  const net = buildCanonicalBoardNetlist({
    supplyV: 5.0,
    components: [{ id: 'r_uno', kind: 'resistor', label: 'R1', valueOhm: 1000, pinA: 'E12', pinB: 'F12' }],
    jumpers: [
      { id: 'j_vcc', from: 'UNO_5V', to: 'A12', color: '#ef4444' },
      { id: 'j_gnd', from: 'UNO_GND', to: 'J12', color: '#1e293b' },
    ],
  });
  assert.equal(net.powerRailShort, false);
  assert.ok(net.mnaPayload);
  const comp = net.components.find((c) => c.id === 'r_uno');
  assert.equal(comp.netA, 'vdd');
  assert.equal(comp.netB, 'gnd');
});