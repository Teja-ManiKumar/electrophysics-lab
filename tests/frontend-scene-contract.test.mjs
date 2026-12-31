import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import {
  CameraOriginF64,
  SCENE_SCHEMA_VERSION,
  VALID_WORKSPACE_IDS,
  isOfflineAssetUri,
  recenterToCameraOrigin,
  validateSceneDescriptor,
} from '../apps/electrophysics-3d/src/engine/sceneContractCore.mjs';

test('recenterToCameraOrigin preserves 130 nm delta precision at 1.0 m world offset', () => {
  const gatePitchM = 130e-9;
  const originM = [1.0, -0.5, 2.0];
  const worldA = [1.0, -0.5, 2.0];
  const worldB = [1.0 + gatePitchM, -0.5 + gatePitchM * 0.5, 2.0 - gatePitchM];

  // Confirm naive Float32 world coordinates suffer severe quantization (>10 nm error) at 1.0 m
  // because 1 ULP of Float32 at 1.0 is 2^-23 ~= 119.2 nm.
  const f32QuantizedDelta = Math.fround(worldB[0]) - Math.fround(worldA[0]);
  assert.ok(Math.abs(f32QuantizedDelta - gatePitchM) > 1e-8, `expected Float32 error >10 nm, got ${f32QuantizedDelta - gatePitchM}`);

  // Double-precision floating-origin recentering preserves full nanometer resolution
  const [dx, dy, dz] = recenterToCameraOrigin(worldB, originM);
  assert.ok(Math.abs(dx - gatePitchM) < 1e-15, `expected ~130 nm dx, got ${dx}`);
  assert.ok(Math.abs(dy - gatePitchM * 0.5) < 1e-15, `expected ~65 nm dy, got ${dy}`);
  assert.ok(Math.abs(dz + gatePitchM) < 1e-15, `expected ~-130 nm dz, got ${dz}`);

  // Even after narrowing the recentered delta to Float32 for GPU submission, precision holds
  assert.ok(Math.abs(Math.fround(dx) - gatePitchM) < 1e-13);

  const origin = new CameraOriginF64(originM);
  const shifted = origin.recenter(worldB);
  assert.deepEqual(shifted, [dx, dy, dz]);
  origin.setOrigin([0, 0, 0]);
  assert.deepEqual(origin.getOrigin(), [0, 0, 0]);
});

test('validateSceneDescriptor accepts valid descriptors for all 6 studio workspaces', () => {
  assert.deepEqual([...VALID_WORKSPACE_IDS], ['quantum', 'silicon', 'logic', 'soc', 'board', 'multiphysics']);
  const scaleByLab = {
    quantum: 'cm',
    silicon: 'um',
    logic: 'um',
    soc: 'mm',
    board: 'mm',
    multiphysics: 'SI',
  };
  for (const workspaceId of VALID_WORKSPACE_IDS) {
    const validated = validateSceneDescriptor({
      schemaVersion: SCENE_SCHEMA_VERSION,
      workspaceId,
      scaleUnit: scaleByLab[workspaceId],
      originM: [0, 0, 0],
      lightingPreset: 'obsidian-studio',
      assets: [
        {
          id: `${workspaceId}-hero`,
          uri: `assets/hero/${workspaceId}.glb`,
          positionM: [0.001, 0, -0.002],
        },
      ],
      epwfChannel: `${workspaceId}.field.default`,
    });
    assert.equal(validated.schemaVersion, 'ep-scene/1');
    assert.equal(validated.workspaceId, workspaceId);
    assert.deepEqual(validated.assets[0].scale, [1, 1, 1]);
    assert.deepEqual(validated.assets[0].rotationRad, [0, 0, 0]);
  }
});

test('validateSceneDescriptor rejects invalid schemas, non-finite coords, and external URIs fail-closed', () => {
  const base = {
    schemaVersion: 'ep-scene/1',
    workspaceId: 'quantum',
    scaleUnit: 'cm',
    originM: [0, 0, 0],
    lightingPreset: 'obsidian-studio',
    assets: [{ id: 'cryo', uri: './assets/cryo.glb', positionM: [0, 0, 0] }],
    epwfChannel: 'quantum.cryo.thermal',
  };

  assert.throws(() => validateSceneDescriptor({ ...base, schemaVersion: 'ep-scene/99' }), RangeError);
  assert.throws(() => validateSceneDescriptor({ ...base, workspaceId: 'unknown-lab' }), RangeError);
  assert.throws(() => validateSceneDescriptor({ ...base, originM: [Number.NaN, 0, 0] }), RangeError);
  assert.throws(() => validateSceneDescriptor({ ...base, originM: [0, Number.POSITIVE_INFINITY, 0] }), RangeError);
  assert.throws(
    () => validateSceneDescriptor({ ...base, assets: [{ id: 'bad', positionM: [0, Number.NEGATIVE_INFINITY, 0] }] }),
    RangeError
  );
  assert.throws(
    () => validateSceneDescriptor({ ...base, assets: [{ id: 'ext-https', uri: 'https://example.com/model.glb', positionM: [0, 0, 0] }] }),
    RangeError
  );
  assert.throws(
    () => validateSceneDescriptor({ ...base, assets: [{ id: 'ext-http', uri: 'http://example.com/model.glb', positionM: [0, 0, 0] }] }),
    RangeError
  );
  assert.throws(
    () => validateSceneDescriptor({ ...base, assets: [{ id: 'proto-rel', uri: '//cdn.example.com/model.glb', positionM: [0, 0, 0] }] }),
    RangeError
  );
  assert.throws(
    () => validateSceneDescriptor({ ...base, assets: [{ id: 'trav', uri: '../secret/model.glb', positionM: [0, 0, 0] }] }),
    RangeError
  );

  assert.equal(isOfflineAssetUri('assets/hero/cryo.glb'), true);
  assert.equal(isOfflineAssetUri('./assets/hero/cryo.glb'), true);
  assert.equal(isOfflineAssetUri('https://example.com/cryo.glb'), false);
  assert.equal(isOfflineAssetUri('http://example.com/cryo.glb'), false);
  assert.equal(isOfflineAssetUri('javascript:alert(1)'), false);
  assert.equal(isOfflineAssetUri('data:application/octet-stream;base64,AA=='), false);
});

test('sceneContract.ts bridges GLTFLoader with offline-only fail-closed guard and zero external URLs', () => {
  const src = readFileSync(new URL('../apps/electrophysics-3d/src/engine/sceneContract.ts', import.meta.url), 'utf8');
  assert.match(src, /three\/examples\/jsm\/loaders\/GLTFLoader\.js/);
  assert.match(src, /isOfflineAssetUri/);
  assert.doesNotMatch(src, /https?:\/\//i);
});
