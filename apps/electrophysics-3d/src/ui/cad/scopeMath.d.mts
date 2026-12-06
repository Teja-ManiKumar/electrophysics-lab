export const SCOPE_VOLTS_PER_DIV: readonly number[];
export const SCOPE_TIME_PER_DIV_MS: readonly number[];
export const VERTICAL_DIVISIONS: number;
export const HORIZONTAL_DIVISIONS: number;

export function valueToScopeY(
  value: number,
  height: number,
  voltsPerDiv?: number,
  autoMax?: number,
  padY?: number,
): number;

export function findTriggerIndex(
  samples: ArrayLike<number>,
  count: number,
  level: number,
  slope?: 'auto' | 'rising' | 'falling',
): number;

export interface ScopeCursorMetrics {
  t1Ms: number;
  t2Ms: number;
  dtMs: number;
  freqHz: number | null;
  v1: number;
  v2: number;
  dv: number;
  vMin: number;
  vMax: number;
  vPP: number;
}

export function computeCursorMetrics(
  samples: ArrayLike<number>,
  count: number,
  sampleIntervalMs: number,
  cursorAFrac: number,
  cursorBFrac: number,
): ScopeCursorMetrics;