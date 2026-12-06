import test from 'node:test';
import assert from 'node:assert/strict';
import { evaluateGovernorWindow } from '../apps/electrophysics-3d/src/engine/qualityGovernorPolicy.mjs';
import { resistorColorBandsHex } from '../apps/electrophysics-3d/src/bays/board/resistorBands.mjs';

test('Priority 3 (v6.1): Quality Governor holds High on minor dips & background tabs, steps only after 2 consecutive slow windows', () => {
  // 50 FPS should never degrade High
  const r50 = evaluateGovernorWindow({ currentQuality: 'high', measuredFps: 50, consecutiveSlowWindows: 0 });
  assert.equal(r50.nextQuality, null);
  assert.equal(r50.consecutiveSlowWindows, 0);

  // Hidden tab resets counter and never degrades
  const rHidden = evaluateGovernorWindow({ currentQuality: 'high', measuredFps: 5, consecutiveSlowWindows: 1, tabHidden: true });
  assert.equal(rHidden.nextQuality, null);
  assert.equal(rHidden.consecutiveSlowWindows, 0);

  // First slow window (< 38 FPS) warns without stepping down yet
  const rSlow1 = evaluateGovernorWindow({ currentQuality: 'high', measuredFps: 32, consecutiveSlowWindows: 0 });
  assert.equal(rSlow1.nextQuality, null);
  assert.equal(rSlow1.consecutiveSlowWindows, 1);

  // Second consecutive slow window steps High -> Medium
  const rSlow2 = evaluateGovernorWindow({ currentQuality: 'high', measuredFps: 31, consecutiveSlowWindows: 1 });
  assert.equal(rSlow2.nextQuality, 'medium');

  // Medium holds at 30 FPS (only drops to Low below 26 FPS)
  const rMed = evaluateGovernorWindow({ currentQuality: 'medium', measuredFps: 30, consecutiveSlowWindows: 1 });
  assert.equal(rMed.nextQuality, null);
});

test('Priority 3 (v6.1): EIA 4-band resistor color codes match 1k, 2.2k, and 470 ohm', () => {
  // 1k = Brown, Black, Red, Gold
  assert.deepEqual(resistorColorBandsHex(1000), [0x8b4513, 0x111827, 0xdc2626, 0xd4af37]);
  // 2.2k = Red, Red, Red, Gold
  assert.deepEqual(resistorColorBandsHex(2200), [0xdc2626, 0xdc2626, 0xdc2626, 0xd4af37]);
  // 470 = Yellow, Violet, Brown, Gold
  assert.deepEqual(resistorColorBandsHex(470), [0xeab308, 0x9333ea, 0x8b4513, 0xd4af37]);
});