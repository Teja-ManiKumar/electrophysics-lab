import * as THREE from 'three';
import { GLTFLoader } from 'three/examples/jsm/loaders/GLTFLoader.js';
import {
  CameraOriginF64,
  SCENE_SCHEMA_VERSION,
  VALID_LIGHTING_PRESETS,
  VALID_SCALE_UNITS,
  VALID_WORKSPACE_IDS,
  isOfflineAssetUri,
  recenterToCameraOrigin,
  validateSceneDescriptor,
} from './sceneContractCore.mjs';

export type Vec3F64 = readonly [number, number, number];
export type SceneWorkspaceId = 'quantum' | 'silicon' | 'logic' | 'soc' | 'board' | 'multiphysics';
export type SceneScaleUnit = 'm' | 'cm' | 'mm' | 'um' | 'nm' | 'SI';
export type SceneLightingPreset = 'obsidian-studio' | 'cleanroom-neutral' | 'cryo-dark' | 'thermal-inspect';

export interface SceneAssetDescriptor {
  id: string;
  uri?: string;
  positionM: Vec3F64;
  rotationRad?: Vec3F64;
  scale?: number | Vec3F64;
}

export interface SceneDescriptor {
  schemaVersion: typeof SCENE_SCHEMA_VERSION;
  workspaceId: SceneWorkspaceId;
  scaleUnit: SceneScaleUnit;
  originM: Vec3F64;
  lightingPreset: SceneLightingPreset;
  assets: SceneAssetDescriptor[];
  epwfChannel: string;
}

export interface ResolvedHeroAsset {
  source: 'glb' | 'procedural';
  group: THREE.Group;
  uri?: string;
}

export {
  CameraOriginF64,
  SCENE_SCHEMA_VERSION,
  VALID_LIGHTING_PRESETS,
  VALID_SCALE_UNITS,
  VALID_WORKSPACE_IDS,
  isOfflineAssetUri,
  recenterToCameraOrigin,
  validateSceneDescriptor,
};

/**
 * Offline-only registry bridging procedural cadGeometry rigs with optional
 * locally bundled .glb hero overrides. Any external URI (http/https/ws/ftp/etc.)
 * is rejected fail-closed so WebView2 never violates CSP or offline invariants.
 */
export class HeroAssetRegistry {
  private readonly entries = new Map<string, string>();
  private readonly loader: GLTFLoader;

  constructor(loader: GLTFLoader = new GLTFLoader()) {
    this.loader = loader;
  }

  register(assetId: string, localGlbUri: string): void {
    const id = assetId.trim();
    if (!id) throw new RangeError('assetId must be a non-empty string');
    if (!isOfflineAssetUri(localGlbUri)) {
      throw new RangeError(`Hero asset URI rejected (offline local paths only): ${localGlbUri}`);
    }
    this.entries.set(id, localGlbUri.trim());
  }

  unregister(assetId: string): boolean {
    return this.entries.delete(assetId.trim());
  }

  listRegistered(): Array<{ assetId: string; uri: string }> {
    return [...this.entries.entries()].map(([assetId, uri]) => ({ assetId, uri }));
  }

  clear(): void {
    this.entries.clear();
  }

  async resolveOrFallback(assetId: string, buildProcedural: () => THREE.Group): Promise<ResolvedHeroAsset> {
    const uri = this.entries.get(assetId.trim());
    if (!uri) {
      return { source: 'procedural', group: buildProcedural() };
    }
    if (!isOfflineAssetUri(uri)) {
      throw new RangeError(`Hero asset URI rejected (offline local paths only): ${uri}`);
    }
    try {
      const gltf = await this.loader.loadAsync(uri);
      const root = new THREE.Group();
      root.name = `hero-glb-${assetId.trim()}`;
      root.add(gltf.scene);
      return { source: 'glb', group: root, uri };
    } catch {
      return { source: 'procedural', group: buildProcedural() };
    }
  }
}
