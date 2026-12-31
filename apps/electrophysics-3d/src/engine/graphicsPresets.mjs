// Universal Graphics Quality Presets (WP-7.2 / Law 8).
// Plain ESM so Node unit tests verify the exact renderer/material tier rules.

export const GRAPHICS_PRESETS = Object.freeze(['ultra', 'high', 'medium', 'low']);

export const GRAPHICS_PRESET_CONFIG = Object.freeze({
  ultra: Object.freeze({
    id: 'ultra',
    label: 'Ultra',
    maxPixelRatio: 2.0,
    minPixelRatio: 1.0,
    shadows: true,
    bloom: true,
    transmission: true,
    clearcoatScale: 1.0,
    iridescenceScale: 1.0,
    normalScaleFactor: 1.0,
    lodDistanceScale: 1.6,
    streamlineDensity: 1.0,
    shaderDetail: 1.0,
  }),
  high: Object.freeze({
    id: 'high',
    label: 'High',
    maxPixelRatio: 1.5,
    minPixelRatio: 1.0,
    shadows: true,
    bloom: true,
    transmission: false,
    clearcoatScale: 1.0,
    iridescenceScale: 1.0,
    normalScaleFactor: 1.0,
    lodDistanceScale: 1.2,
    streamlineDensity: 0.75,
    shaderDetail: 0.85,
  }),
  medium: Object.freeze({
    id: 'medium',
    label: 'Medium',
    maxPixelRatio: 1.0,
    minPixelRatio: 1.0,
    shadows: false,
    bloom: true,
    transmission: false,
    clearcoatScale: 0.5,
    iridescenceScale: 0.0,
    normalScaleFactor: 0.65,
    lodDistanceScale: 0.85,
    streamlineDensity: 0.45,
    shaderDetail: 0.6,
  }),
  low: Object.freeze({
    id: 'low',
    label: 'Low',
    maxPixelRatio: 0.75,
    minPixelRatio: 0.75,
    shadows: false,
    bloom: false,
    transmission: false,
    clearcoatScale: 0.0,
    iridescenceScale: 0.0,
    normalScaleFactor: 0.35,
    lodDistanceScale: 0.55,
    streamlineDensity: 0.25,
    shaderDetail: 0.35,
  }),
});

export function getGraphicsPresetConfig(level) {
  if (typeof level !== 'string' || !Object.prototype.hasOwnProperty.call(GRAPHICS_PRESET_CONFIG, level)) {
    throw new RangeError(`Unknown graphics preset: ${String(level)}`);
  }
  return GRAPHICS_PRESET_CONFIG[level];
}

export function computePresetPixelRatio(level, devicePixelRatio = 1) {
  const cfg = getGraphicsPresetConfig(level);
  const dpr = Number.isFinite(devicePixelRatio) && devicePixelRatio > 0 ? devicePixelRatio : 1;
  if (level === 'low') return cfg.maxPixelRatio;
  return Math.min(dpr, cfg.maxPixelRatio);
}

export function nextLowerPreset(level) {
  const idx = GRAPHICS_PRESETS.indexOf(level);
  if (idx === -1) throw new RangeError(`Unknown graphics preset: ${String(level)}`);
  return idx < GRAPHICS_PRESETS.length - 1 ? GRAPHICS_PRESETS[idx + 1] : null;
}
