import test from 'node:test';
import assert from 'node:assert/strict';
import {
  buildBreadboardSnapPoints,
  findNearestBreadboardHole,
} from '../apps/electrophysics-3d/src/bays/board/boardSnap.mjs';

function mockHoleCoordsMm(id) {
  if (id === 'top+') return { x: 0, z: -21.5 };
  if (id === 'top-') return { x: 0, z: -18.5 };
  if (id === 'bot+') return { x: 0, z: 18.5 };
  if (id === 'bot-') return { x: 0, z: 21.5 };
  const m = /^([A-J])(\d+)$/.exec(id);
  const row = m[1];
  const col = Number(m[2]);
  const x = (col - 15.5) * 2.54;
  const topIdx = ['A', 'B', 'C', 'D', 'E'].indexOf(row);
  const z = topIdx >= 0 ? -12.7 + topIdx * 2.54 : 2.54 + ['F', 'G', 'H', 'I', 'J'].indexOf(row) * 2.54;
  return { x, z };
}

test('Priority 2 (v6.1): buildBreadboardSnapPoints emits 300 tie-strip + 100 rail sockets', () => {
  const pts = buildBreadboardSnapPoints(mockHoleCoordsMm, 0.085);
  assert.equal(pts.length, 400);
});

test('Priority 2 (v6.1): findNearestBreadboardHole snaps accurately to tie-strips and rails', () => {
  const pts = buildBreadboardSnapPoints(mockHoleCoordsMm, 0.085);
  const e14 = mockHoleCoordsMm('E14');
  const hit = findNearestBreadboardHole(e14.x * 0.085 + 0.03, e14.z * 0.085 - 0.02, pts);
  assert.equal(hit?.holeId, 'E14');

  const railHit = findNearestBreadboardHole(-10 * 2.54 * 0.085, -21.5 * 0.085 + 0.01, pts);
  assert.equal(railHit?.holeId, 'top+');

  const miss = findNearestBreadboardHole(99, 99, pts);
  assert.equal(miss, null);
});