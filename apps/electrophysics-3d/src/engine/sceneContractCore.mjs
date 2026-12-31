// @ts-nocheck
// Plain ECMAScript core so root Node CI can unit-test the renderer-neutral
// scene contract and f64 floating-origin math without WebGL or transpilation.

export const SCENE_SCHEMA_VERSION = 'ep-scene/1';

export const VALID_WORKSPACE_IDS = Object.freeze([
  'quantum',
  'silicon',
  'logic',
  'soc',
  'board',
  'multiphysics',
]);

export const VALID_SCALE_UNITS = Object.freeze(['m', 'cm', 'mm', 'um', 'nm', 'SI']);

export const VALID_LIGHTING_PRESETS = Object.freeze([
  'obsidian-studio',
  'cleanroom-neutral',
  'cryo-dark',
  'thermal-inspect',
]);

function isFiniteVec3(v) {
  return (
    Array.isArray(v) &&
    v.length === 3 &&
    typeof v[0] === 'number' &&
    typeof v[1] === 'number' &&
    typeof v[2] === 'number' &&
    Number.isFinite(v[0]) &&
    Number.isFinite(v[1]) &&
    Number.isFinite(v[2])
  );
}

/**
 * Subtract a double-precision (f64) camera origin from a world-space position
 * before narrowing to Float32 for GPU submission, preventing vertex jitter when
 * zooming between 1 m cryostats and 130 nm MOSFET gates.
 */
export function recenterToCameraOrigin(worldPosM, cameraOriginM) {
  if (!isFiniteVec3(worldPosM)) {
    throw new RangeError('worldPosM must be a finite [x, y, z] f64 tuple');
  }
  if (!isFiniteVec3(cameraOriginM)) {
    throw new RangeError('cameraOriginM must be a finite [x, y, z] f64 tuple');
  }
  return [
    worldPosM[0] - cameraOriginM[0],
    worldPosM[1] - cameraOriginM[1],
    worldPosM[2] - cameraOriginM[2],
  ];
}

/** Stateful double-precision (f64) floating-origin anchor for multi-scale scenes. */
export class CameraOriginF64 {
  #originM;

  constructor(originM = [0, 0, 0]) {
    if (!isFiniteVec3(originM)) {
      throw new RangeError('originM must be a finite [x, y, z] f64 tuple');
    }
    this.#originM = [originM[0], originM[1], originM[2]];
  }

  getOrigin() {
    return [this.#originM[0], this.#originM[1], this.#originM[2]];
  }

  setOrigin(originM) {
    if (!isFiniteVec3(originM)) {
      throw new RangeError('originM must be a finite [x, y, z] f64 tuple');
    }
    this.#originM = [originM[0], originM[1], originM[2]];
  }

  recenter(worldPosM) {
    return recenterToCameraOrigin(worldPosM, this.#originM);
  }
}

/**
 * Fail-closed offline URI guard. Accepts only local relative/bundled asset paths
 * and rejects external network schemes (http, https, protocol-relative //, ws, ftp)
 * as well as javascript/data/blob schemes and parent directory traversal.
 */
export function isOfflineAssetUri(uri) {
  if (typeof uri !== 'string') return false;
  const trimmed = uri.trim();
  if (trimmed.length === 0) return false;
  if (trimmed.startsWith('//')) return false;
  if (/^[a-zA-Z][a-zA-Z0-9+.-]*:/.test(trimmed)) return false;
  if (trimmed.includes('\\')) return false;
  const segments = trimmed.split('/');
  if (segments.some((seg) => seg === '..')) return false;
  return true;
}

function validateAsset(asset, index) {
  if (!asset || typeof asset !== 'object') {
    throw new RangeError(`assets[${index}] must be an object`);
  }
  if (typeof asset.id !== 'string' || asset.id.trim().length === 0) {
    throw new RangeError(`assets[${index}].id must be a non-empty string`);
  }
  if (asset.uri !== undefined) {
    if (!isOfflineAssetUri(asset.uri)) {
      throw new RangeError(`assets[${index}].uri rejected (offline bundled paths only): ${String(asset.uri)}`);
    }
  }
  if (!isFiniteVec3(asset.positionM)) {
    throw new RangeError(`assets[${index}].positionM must be a finite [x, y, z] f64 tuple`);
  }
  if (asset.rotationRad !== undefined && !isFiniteVec3(asset.rotationRad)) {
    throw new RangeError(`assets[${index}].rotationRad must be a finite [x, y, z] tuple`);
  }
  if (asset.scale !== undefined) {
    if (typeof asset.scale === 'number') {
      if (!Number.isFinite(asset.scale) || asset.scale <= 0) {
        throw new RangeError(`assets[${index}].scale must be positive and finite`);
      }
    } else if (!isFiniteVec3(asset.scale) || asset.scale.some((s) => s <= 0)) {
      throw new RangeError(`assets[${index}].scale must be positive finite [x, y, z]`);
    }
  }
  return {
    id: asset.id.trim(),
    ...(asset.uri !== undefined ? { uri: asset.uri.trim() } : {}),
    positionM: [asset.positionM[0], asset.positionM[1], asset.positionM[2]],
    rotationRad: asset.rotationRad ? [asset.rotationRad[0], asset.rotationRad[1], asset.rotationRad[2]] : [0, 0, 0],
    scale: Array.isArray(asset.scale)
      ? [asset.scale[0], asset.scale[1], asset.scale[2]]
      : typeof asset.scale === 'number'
        ? [asset.scale, asset.scale, asset.scale]
        : [1, 1, 1],
  };
}

/**
 * Fail-closed validator for renderer-neutral ep-scene/1 descriptors shared
 * between the current WebGL renderer, bundled .glb hero assets, and future
 * native wgpu viewports.
 */
export function validateSceneDescriptor(descriptor) {
  if (!descriptor || typeof descriptor !== 'object') {
    throw new RangeError('SceneDescriptor must be an object');
  }
  if (descriptor.schemaVersion !== SCENE_SCHEMA_VERSION) {
    throw new RangeError(`Unsupported scene schemaVersion: ${String(descriptor.schemaVersion)}`);
  }
  if (!VALID_WORKSPACE_IDS.includes(descriptor.workspaceId)) {
    throw new RangeError(`Unsupported workspaceId: ${String(descriptor.workspaceId)}`);
  }
  if (!VALID_SCALE_UNITS.includes(descriptor.scaleUnit)) {
    throw new RangeError(`Unsupported scaleUnit: ${String(descriptor.scaleUnit)}`);
  }
  if (!isFiniteVec3(descriptor.originM)) {
    throw new RangeError('originM must be a finite [x, y, z] f64 tuple');
  }
  if (!VALID_LIGHTING_PRESETS.includes(descriptor.lightingPreset)) {
    throw new RangeError(`Unsupported lightingPreset: ${String(descriptor.lightingPreset)}`);
  }
  if (!Array.isArray(descriptor.assets)) {
    throw new RangeError('assets must be an array');
  }
  if (typeof descriptor.epwfChannel !== 'string' || descriptor.epwfChannel.trim().length === 0) {
    throw new RangeError('epwfChannel must be a non-empty string');
  }

  return {
    schemaVersion: SCENE_SCHEMA_VERSION,
    workspaceId: descriptor.workspaceId,
    scaleUnit: descriptor.scaleUnit,
    originM: [descriptor.originM[0], descriptor.originM[1], descriptor.originM[2]],
    lightingPreset: descriptor.lightingPreset,
    assets: descriptor.assets.map((asset, i) => validateAsset(asset, i)),
    epwfChannel: descriptor.epwfChannel.trim(),
  };
}
