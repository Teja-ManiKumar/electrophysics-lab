/**
 * Priority 3 (v6.1) — Hysteresis FPS Quality Governor Policy.
 * Prevents integrated GPUs from prematurely collapsing from High -> Low on
 * transient shader compiles, bay switches, or backgrounded browser tabs.
 */
import { nextLowerPreset } from './graphicsPresets.mjs';

export const GOVERNOR_DEFAULTS = Object.freeze({
  warmupMs: 2500,
  windowMs: 3000,
  stepDownFps: 38,
  lowFloorFps: 26,
  requiredSlowWindows: 2,
});

/**
 * Evaluate one measurement window and return the next quality preset (or null to hold).
 */
export function evaluateGovernorWindow({
  currentQuality,
  measuredFps,
  consecutiveSlowWindows,
  tabHidden = false,
  degradedOnce = false,
  cfg = GOVERNOR_DEFAULTS,
}) {
  if (tabHidden || !Number.isFinite(measuredFps) || measuredFps <= 0) {
    return { nextQuality: null, consecutiveSlowWindows: 0 };
  }

  const threshold = currentQuality === 'medium' ? cfg.lowFloorFps : cfg.stepDownFps;
  if (measuredFps >= threshold) {
    return { nextQuality: null, consecutiveSlowWindows: 0 };
  }

  const nextSlow = consecutiveSlowWindows + 1;
  if (nextSlow < cfg.requiredSlowWindows) {
    return { nextQuality: null, consecutiveSlowWindows: nextSlow };
  }

  const lower = nextLowerPreset(currentQuality);
  if (!lower || (currentQuality === 'medium' && degradedOnce)) {
    return { nextQuality: null, consecutiveSlowWindows: 0 };
  }

  return { nextQuality: lower, consecutiveSlowWindows: 0 };
}