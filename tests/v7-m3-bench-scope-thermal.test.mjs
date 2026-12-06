import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  computeCursorMetrics,
  findTriggerIndex,
  valueToScopeY,
} from '../apps/electrophysics-3d/src/ui/cad/scopeMath.mjs';

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');

test('v7.0 M3: valueToScopeY maps calibrated V/div accurately and clamps out-of-range spikes', () => {
  const y0 = valueToScopeY(0, 180, 1.0, 5, 10);
  const y2 = valueToScopeY(2.0, 180, 1.0, 5, 10);
  const y5 = valueToScopeY(5.0, 180, 1.0, 5, 10);
  assert.ok(y2 < y0, 'higher voltage must map to smaller canvas Y');
  assert.ok(y5 < y2, '5V must sit above 2V');
  // 2 V at 1 V/div over 160 px usable / 8 divs = 40 px
  assert.ok(Math.abs((y0 - y2) - 40) < 0.01);
  // Clamping guard
  assert.equal(valueToScopeY(500, 180, 1.0, 5, 10), 10);
});

test('v7.0 M3: findTriggerIndex locks rising and falling threshold crossings', () => {
  const wave = [0.2, 0.8, 1.4, 2.6, 3.1, 2.2, 1.1, 0.4, 0.2, 0.9, 2.1, 3.0];
  assert.equal(findTriggerIndex(wave, wave.length, 2.0, 'rising'), 3);
  assert.equal(findTriggerIndex(wave, wave.length, 2.0, 'falling'), 0); // crossing at idx 6 is outside leading half
  const wave2 = [3.5, 2.8, 1.2, 0.5, 0.3, 0.2, 0.1, 0.1, 0.1, 0.1];
  assert.equal(findTriggerIndex(wave2, wave2.length, 2.0, 'falling'), 2);
});

test('v7.0 M3: computeCursorMetrics returns exact dt, frequency, dV, and Vpp', () => {
  const samples = [0, 1, 2, 3, 4, 5, 4, 3, 2, 1, 0];
  const m = computeCursorMetrics(samples, samples.length, 10, 0.1, 0.6);
  assert.equal(m.t1Ms, 10);
  assert.equal(m.t2Ms, 60);
  assert.equal(m.dtMs, 50);
  assert.equal(m.freqHz, 20);
  assert.equal(m.v1, 1);
  assert.equal(m.v2, 4);
  assert.equal(m.dv, 3);
  assert.equal(m.vPP, 5);
});

test('v7.0 M3: BottomDock routes ep:open-oscilloscope to canonical scope tab and App mounts ThermalLegend', () => {
  const dockSrc = fs.readFileSync(
    path.join(repoRoot, 'apps', 'electrophysics-3d', 'src', 'ui', 'cad', 'BottomDock.tsx'),
    'utf8'
  );
  const appSrc = fs.readFileSync(
    path.join(repoRoot, 'apps', 'electrophysics-3d', 'src', 'App.tsx'),
    'utf8'
  );
  assert.ok(dockSrc.includes("dockTab: 'scope'"), 'ep:open-oscilloscope must set dockTab: scope');
  assert.ok(appSrc.includes('<ThermalLegend'), 'App.tsx must mount ThermalLegend when thermalView is enabled');
});