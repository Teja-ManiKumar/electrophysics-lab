import test from 'node:test';
import assert from 'node:assert/strict';
import {
  GRAPHICS_PRESETS,
  getGraphicsPresetConfig,
} from '../apps/electrophysics-3d/src/engine/graphicsPresets.mjs';
import {
  evaluateGovernorWindow,
  GOVERNOR_DEFAULTS,
} from '../apps/electrophysics-3d/src/engine/qualityGovernorPolicy.mjs';

test('V3-097 Two-Knob graphicsPresets enforce monotonic visual-only scaling with zero physics keys', () => {
  const forbiddenPhysicsKeys = ['tolerance', 'reltol', 'abstol', 'dt', 'timestep', 'meshOrder', 'solver'];
  const lodScales = [];
  const densities = [];
  const details = [];
  for (const tier of GRAPHICS_PRESETS) {
    const cfg = getGraphicsPresetConfig(tier);
    for (const k of Object.keys(cfg)) {
      for (const bad of forbiddenPhysicsKeys) {
        assert.equal(k.toLowerCase().includes(bad.toLowerCase()), false, `physics key leaked: ${k}`);
      }
    }
    lodScales.push(cfg.lodDistanceScale);
    densities.push(cfg.streamlineDensity);
    details.push(cfg.shaderDetail);
  }
  for (let i = 0; i < lodScales.length - 1; i++) {
    assert.ok(lodScales[i] > lodScales[i + 1], `lodDistanceScale must strictly decrease: ${lodScales}`);
    assert.ok(densities[i] > densities[i + 1], `streamlineDensity must strictly decrease: ${densities}`);
    assert.ok(details[i] > details[i + 1], `shaderDetail must strictly decrease: ${details}`);
  }
});

test('V3-097 qualityGovernorPolicy enforces hysteresis, tab-hidden reset, and NaN safety', () => {
  const firstSlow = evaluateGovernorWindow({
    currentQuality: 'high',
    measuredFps: 20,
    consecutiveSlowWindows: 0,
  });
  assert.equal(firstSlow.nextQuality, null);
  assert.equal(firstSlow.consecutiveSlowWindows, 1);

  const secondSlow = evaluateGovernorWindow({
    currentQuality: 'high',
    measuredFps: 20,
    consecutiveSlowWindows: firstSlow.consecutiveSlowWindows,
  });
  assert.equal(secondSlow.nextQuality, 'medium');
  assert.equal(secondSlow.consecutiveSlowWindows, 0);

  const hidden = evaluateGovernorWindow({
    currentQuality: 'high',
    measuredFps: 5,
    consecutiveSlowWindows: GOVERNOR_DEFAULTS.requiredSlowWindows - 1,
    tabHidden: true,
  });
  assert.equal(hidden.nextQuality, null);
  assert.equal(hidden.consecutiveSlowWindows, 0);

  const badFps = evaluateGovernorWindow({
    currentQuality: 'ultra',
    measuredFps: Number.NaN,
    consecutiveSlowWindows: 1,
  });
  assert.equal(badFps.nextQuality, null);
  assert.equal(badFps.consecutiveSlowWindows, 0);
});
