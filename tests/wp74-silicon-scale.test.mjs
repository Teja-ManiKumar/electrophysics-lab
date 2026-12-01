import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';

const root = new URL('../', import.meta.url);
const src = readFileSync(new URL('apps/electrophysics-3d/src/bays/silicon/waferView.ts', root), 'utf8');
const mod = await import('data:text/javascript;base64,' + Buffer.from(src).toString('base64'));

test('WP-7.4 validates Silicon view modes, declared um Q4 transform and camera pose round-trip', () => {
  assert.equal(mod.DEFAULT_SILICON_VIEW_MODE, 'wafer');
  assert.equal(mod.validateSiliconViewMode('wafer'), 'wafer');
  assert.equal(mod.validateSiliconViewMode('q4-stack'), 'q4-stack');
  assert.throws(() => mod.validateSiliconViewMode('macro-zoom'), RangeError);

  const transform = mod.createQ4StageTransform({
    units: 'um',
    verticalExaggeration: 3,
    substrateClipUm: 2.72,
    substrateTrueThicknessUm: 525,
    source: 'data/cad-specs/01_sky130_primitives_geometry.json',
  });
  assert.equal(transform.units, 'um');
  assert.equal(transform.sceneUnitsPerUm, 1);
  assert.deepEqual([...transform.origin], [0, 0, 0]);
  assert.throws(() => mod.createQ4StageTransform({ units: 'mm', verticalExaggeration: 3 }), RangeError);

  const frame = mod.computeQ4CameraFrame(11.4, 4.2);
  assert.ok(frame.radius >= 11.5);
  assert.throws(() => mod.computeQ4CameraFrame(0, 4.2), RangeError);

  const makeVec = (x, y, z) => ({ x, y, z, set(nx, ny, nz) { this.x = nx; this.y = ny; this.z = nz; } });
  const rig = {
    target: makeVec(0.5, 1.2, -0.3),
    goalTarget: makeVec(0.5, 1.2, -0.3),
    radius: 14.5,
    goalRadius: 14.5,
    azimuth: 0.42,
    goalAzimuth: 0.42,
    elevation: 0.61,
    goalElevation: 0.61,
  };
  const saved = mod.captureCameraPose(rig);
  mod.applyCameraPose(rig, frame, true);
  assert.equal(rig.radius, frame.radius);
  assert.equal(rig.azimuth, frame.azimuth);

  mod.applyCameraPose(rig, saved, true);
  assert.equal(rig.radius, 14.5);
  assert.equal(rig.azimuth, 0.42);
  assert.equal(rig.target.x, 0.5);
  assert.equal(rig.target.z, -0.3);
});

test('WP-7.4 spring-loaded probe contact animates approach to seated compression deterministically', () => {
  const st = mod.createProbeContactState(7, 'resistor_1', 0.4, 1.85, -0.2, { immediate: false });
  assert.equal(st.contacted, false);
  assert.ok(st.currentY > st.contactY);
  assert.equal(st.springCompression, 0);

  for (let i = 0; i < 15; i++) mod.stepProbeContact(st, 0.02);
  assert.equal(st.contacted, true);
  assert.ok(Math.abs(st.currentY - st.contactY) <= mod.PROBE_CONTACT_TOLERANCE);
  assert.equal(st.springCompression, mod.PROBE_MAX_SPRING_COMPRESSION);

  mod.retargetProbeContact(st, 1.1, 1.85, 0.3, 'resistor_2');
  assert.equal(st.contacted, false);
  assert.equal(st.targetId, 'resistor_2');
  assert.throws(() => mod.createProbeContactState(8, 'bad', Number.NaN, 1, 0), RangeError);
});
