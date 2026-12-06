/**
 * Priority 2 (v6.1) — Pure 3D Breadboard Socket Snapper.
 * Maps a local-space (x, z) hit on the breadboard surface to the nearest
 * tie-strip hole (A1..J30) or power-rail socket (top+, top-, bot+, bot-).
 */

export const BOARD_COLS = 30;
export const TOP_ROWS = ['A', 'B', 'C', 'D', 'E'];
export const BOT_ROWS = ['F', 'G', 'H', 'I', 'J'];
export const RAIL_IDS = ['top+', 'top-', 'bot+', 'bot-'];

/**
 * Build world-local snap coordinates for all 300 tie-strip holes + 100 rail sockets
 * using the canonical `holeCoordsMm` function from schematicSync.
 */
export function buildBreadboardSnapPoints(holeCoordsMm, mmToWorld = 0.085) {
  const points = [];
  for (let col = 1; col <= BOARD_COLS; col++) {
    for (const row of [...TOP_ROWS, ...BOT_ROWS]) {
      const holeId = `${row}${col}`;
      const c = holeCoordsMm(holeId);
      if (c && Number.isFinite(c.x) && Number.isFinite(c.z)) {
        points.push({ holeId, x: c.x * mmToWorld, z: c.z * mmToWorld });
      }
    }
  }
  for (const railId of RAIL_IDS) {
    const rc = holeCoordsMm(railId);
    if (!rc || !Number.isFinite(rc.z)) continue;
    const zWorld = rc.z * mmToWorld;
    for (let i = 0; i < 25; i++) {
      const xMm = (i - 12) * 2.54;
      points.push({ holeId: railId, x: xMm * mmToWorld, z: zWorld });
    }
  }
  return points;
}

/**
 * Find the closest breadboard socket to a local (x, z) surface hit within `maxDist`.
 */
export function findNearestBreadboardHole(localX, localZ, snapPoints, maxDist = 0.34) {
  if (!Number.isFinite(localX) || !Number.isFinite(localZ) || !Array.isArray(snapPoints)) {
    return null;
  }
  let best = null;
  let bestD2 = maxDist * maxDist;
  for (const pt of snapPoints) {
    const dx = pt.x - localX;
    const dz = pt.z - localZ;
    const d2 = dx * dx + dz * dz;
    if (d2 <= bestD2) {
      bestD2 = d2;
      best = { holeId: pt.holeId, x: pt.x, z: pt.z, dist: Math.sqrt(d2) };
    }
  }
  return best;
}

/**
 * Build all 400 breadboard snap sockets plus all 24 Arduino Uno R3 header sockets.
 */
export function buildBoardAndUnoSnapPoints(holeCoordsMm, unoHeaderPins, mmToWorld = 0.085) {
  const boardPts = buildBreadboardSnapPoints(holeCoordsMm, mmToWorld).map((p) => ({
    ...p,
    y: 1.078,
    surface: 'breadboard',
  }));
  const unoPts = Array.isArray(unoHeaderPins)
    ? unoHeaderPins.map((u) => ({
        holeId: u.id,
        x: u.xMm * mmToWorld,
        z: u.zMm * mmToWorld,
        y: 1.312,
        surface: 'uno',
      }))
    : [];
  return [...boardPts, ...unoPts];
}
