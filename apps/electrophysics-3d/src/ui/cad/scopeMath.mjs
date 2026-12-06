/**
 * v7.0 Milestone 3 — Pure Oscilloscope Graticule, Trigger & Cursor Math.
 * Plain ESM so Node unit tests and the Vite bundle share one implementation.
 */

export const SCOPE_VOLTS_PER_DIV = Object.freeze([0, 0.5, 1, 2, 5, 10]); // 0 = Auto
export const SCOPE_TIME_PER_DIV_MS = Object.freeze([50, 100, 250, 500]);
export const VERTICAL_DIVISIONS = 8;
export const HORIZONTAL_DIVISIONS = 10;

/**
 * Map a physical signal sample onto pixel Y inside [padTop, height - padBottom].
 * In calibrated mode (voltsPerDiv > 0), baseline 0 V sits 1 division above the bottom.
 */
export function valueToScopeY(value, height, voltsPerDiv = 0, autoMax = 1, padY = 10) {
  const usableH = Math.max(10, height - padY * 2);
  const v = Number.isFinite(value) ? value : 0;

  if (voltsPerDiv > 0) {
    const pxPerDiv = usableH / VERTICAL_DIVISIONS;
    const zeroY = height - padY - pxPerDiv; // 0 V baseline on division 1 from bottom
    const y = zeroY - (v / voltsPerDiv) * pxPerDiv;
    return Math.max(padY, Math.min(height - padY, y));
  }

  const span = Math.max(1e-6, Math.abs(autoMax));
  const norm = Math.max(-1, Math.min(1, v / span));
  const zeroY = height - padY - usableH * 0.125;
  const y = zeroY - norm * (usableH * 0.8);
  return Math.max(padY, Math.min(height - padY, y));
}

/**
 * Locate the first trigger edge index in the leading half of the sample window.
 * slope: 'auto' | 'rising' | 'falling'
 */
export function findTriggerIndex(samples, count, level, slope = 'auto') {
  if (!samples || count < 3 || slope === 'auto') return 0;
  const searchEnd = Math.max(2, Math.floor(count * 0.5));
  for (let i = 1; i < searchEnd; i++) {
    const prev = samples[i - 1];
    const curr = samples[i];
    if (slope === 'rising' && prev < level && curr >= level) return i;
    if (slope === 'falling' && prev > level && curr <= level) return i;
  }
  return 0;
}

/**
 * Compute dual measurement cursor metrics (T1, T2, dt, frequency, V1, V2, dV, Vpp).
 */
export function computeCursorMetrics(samples, count, sampleIntervalMs, cursorAFrac, cursorBFrac) {
  if (!samples || count <= 0) {
    return {
      t1Ms: 0,
      t2Ms: 0,
      dtMs: 0,
      freqHz: null,
      v1: 0,
      v2: 0,
      dv: 0,
      vMin: 0,
      vMax: 0,
      vPP: 0,
    };
  }

  const clampFrac = (f) => Math.max(0, Math.min(1, Number.isFinite(f) ? f : 0));
  const fA = clampFrac(cursorAFrac);
  const fB = clampFrac(cursorBFrac);
  const lastIdx = Math.max(0, count - 1);
  const idxA = Math.round(fA * lastIdx);
  const idxB = Math.round(fB * lastIdx);

  const dtStep = Math.max(0.001, Number(sampleIntervalMs) || 120);
  const t1Ms = idxA * dtStep;
  const t2Ms = idxB * dtStep;
  const dtMs = t2Ms - t1Ms;
  const freqHz = Math.abs(dtMs) > 1e-6 ? 1000 / Math.abs(dtMs) : null;

  const v1 = Number(samples[idxA] ?? 0);
  const v2 = Number(samples[idxB] ?? 0);

  let vMin = Infinity;
  let vMax = -Infinity;
  for (let i = 0; i < count; i++) {
    const s = Number(samples[i] ?? 0);
    if (s < vMin) vMin = s;
    if (s > vMax) vMax = s;
  }
  if (!Number.isFinite(vMin)) vMin = 0;
  if (!Number.isFinite(vMax)) vMax = 0;

  return {
    t1Ms,
    t2Ms,
    dtMs,
    freqHz,
    v1,
    v2,
    dv: v2 - v1,
    vMin,
    vMax,
    vPP: vMax - vMin,
  };
}