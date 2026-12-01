import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';

const root = new URL('../', import.meta.url);
const read = (p) => readFileSync(new URL(p, root), 'utf8');
const packagesJson = JSON.parse(read('data/cad-specs/02_pcb_bga_soc_packages.json'));

const pkgSource = read('apps/electrophysics-3d/src/bays/soc/packageGeometry.ts')
  .replace("import * as THREE from 'three';", 'const THREE = {};')
  .replace(/^import packages .*;$/m, 'const packages = ' + JSON.stringify(packagesJson) + ';')
  .replace(/^import { createBeveledSlab.*$/m, '');

const pkg = await import('data:text/javascript;base64,' + Buffer.from(pkgSource).toString('base64'));

test('WP-7.3 package spec bindings match sealed 02_pcb_bga_soc_packages.json dimensions and counts', () => {
  const layout = pkg.derivePackageSpec(packagesJson);
  assert.equal(layout.sourceId, '02_pcb_bga_soc_packages');
  assert.equal(layout.pcb.w, 12.5);
  assert.equal(layout.pcb.d, 9.0);
  assert.equal(layout.interposer.w, 10.0);
  assert.equal(layout.interposer.d, 7.0);
  assert.equal(layout.blocks.cpu.tiles, 8);
  assert.equal(layout.blocks.tpu.tiles, 64);
  assert.equal(layout.blocks.gpu.units, 96);
  assert.equal(layout.blocks.mem.stacks.length, 2);
  assert.equal(layout.bga.cols * layout.bga.rows, 40);
  assert.equal(layout.smdCaps.count, 12);
  assert.equal(pkg.computeSmdCapPlacements(layout).length, 12);
});

test('WP-7.3 discrete package view modes snap exactly to configured endpoints and refuse invalid inputs', () => {
  const state = pkg.createPackageTransitionState();
  assert.equal(state.mode, 'cutaway');
  assert.equal(state.dieVisible, true);
  assert.equal(state.transitionComplete, true);
  assert.equal(state.lidY, pkg.PACKAGE_LID_ENDPOINTS.cutaway);

  for (const mode of ['closed', 'exploded', 'cutaway', 'closed', 'cutaway']) {
    pkg.beginPackageTransition(state, mode);
    assert.equal(state.transitionComplete, false);
    for (let step = 0; step < 20; step++) pkg.stepPackageTransition(state, 0.02);
    assert.equal(state.transitionComplete, true, `transition to ${mode} must finish`);
    assert.ok(Math.abs(state.lidY - pkg.PACKAGE_LID_ENDPOINTS[mode]) <= pkg.PACKAGE_LID_TOLERANCE);
    assert.equal(state.dieVisible, mode !== 'closed');
  }

  assert.throws(() => pkg.validatePackageViewMode('floating'), RangeError);
  const bad = structuredClone(packagesJson);
  bad.interposer.dimensions_mm.w = 99;
  assert.throws(() => pkg.derivePackageSpec(bad), RangeError);
});
