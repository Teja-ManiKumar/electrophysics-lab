export interface SnapPoint {
  holeId: string;
  x: number;
  z: number;
}

export interface SnapHit extends SnapPoint {
  dist: number;
}

export function buildBreadboardSnapPoints(
  holeCoordsMm: (holeId: string) => { x: number; z: number },
  mmToWorld?: number,
): SnapPoint[];

export function findNearestBreadboardHole(
  localX: number,
  localZ: number,
  snapPoints: SnapPoint[],
  maxDist?: number,
): SnapHit | null;