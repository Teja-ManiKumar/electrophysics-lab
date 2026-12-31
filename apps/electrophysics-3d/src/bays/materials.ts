import * as THREE from 'three';
import { createPbrTextureCache, PBR_SURFACES } from './pbrTextures.js';
import { getGraphicsPresetConfig } from '../engine/graphicsPresets.mjs';

export type PbrSurface = 'aluminum' | 'gold' | 'brass' | 'copper' | 'silicon' |
  'fr4-green' | 'fr4-black' | 'glass' | 'sapphire';

let currentAnisotropy = 8;
const activeTextures = new Set<THREE.Texture>();

const pbrCache = createPbrTextureCache((spec: { data: Uint8Array<ArrayBuffer>; size: number; colorSpace: string }, name: string) => {
  const texture = new THREE.DataTexture(spec.data, spec.size, spec.size, THREE.RGBAFormat);
  texture.name = name;
  texture.colorSpace = spec.colorSpace === 'srgb' ? THREE.SRGBColorSpace : THREE.NoColorSpace;
  texture.wrapS = texture.wrapT = THREE.RepeatWrapping;
  texture.magFilter = THREE.LinearFilter;
  texture.minFilter = THREE.LinearMipmapLinearFilter;
  texture.generateMipmaps = true;
  texture.anisotropy = currentAnisotropy;
  texture.needsUpdate = true;
  activeTextures.add(texture);
  const origDispose = texture.dispose.bind(texture);
  texture.dispose = () => {
    activeTextures.delete(texture);
    origDispose();
  };
  return texture;
});

/** Configure anisotropic filtering across all cached PBR and canvas textures. */
export function configureMaterialAnisotropy(maxAnisotropy: number): void {
  const clamped = Math.max(1, Math.min(16, Math.floor(Number.isFinite(maxAnisotropy) ? maxAnisotropy : 8)));
  currentAnisotropy = clamped;
  for (const tex of activeTextures) {
    if (tex.anisotropy !== clamped) {
      tex.anisotropy = clamped;
      tex.needsUpdate = true;
    }
  }
}

/** Each material owns one cache lease. Shared MAT lives with the workbench. */
export function applyProceduralPbr<T extends THREE.MeshStandardMaterial>(material: T, surface: PbrSurface): T {
  if (!PBR_SURFACES.includes(surface)) throw new RangeError('Unknown material finish');
  const { maps, release } = pbrCache.acquire(surface, 72, 256);
  material.map = maps.albedo;
  material.normalMap = maps.normal;
  material.roughnessMap = maps.roughness;
  material.normalScale.setScalar(surface === 'glass' || surface === 'sapphire' ? 0.045 : 0.24);
  if (maps.metalness) {
    material.color.setHex(0xffffff);
    material.metalness = 1;
    material.metalnessMap = maps.metalness;
  }
  material.userData.pbrSurface = surface;
  material.userData.baseNormalScale = material.normalScale.x;
  if (material instanceof THREE.MeshPhysicalMaterial) {
    material.userData.baseTransmission = material.transmission;
    material.userData.baseClearcoat = material.clearcoat;
    material.userData.baseIridescence = material.iridescence;
    material.userData.baseAnisotropy = material.anisotropy;
    material.userData.baseOpacity = material.opacity;
    material.userData.baseTransparent = material.transparent;
    if (material.transmission > 0) {
      // Default 'high' tier uses single-pass specular clearcoat glass;
      // multi-pass refractive transmission activates on 'ultra'.
      material.transmission = 0;
      material.transparent = true;
      material.opacity = Math.max(material.userData.baseOpacity, 0.24);
    }
  }
  const dispose = () => {
    material.removeEventListener('dispose', dispose);
    release();
    pbrCache.disposeUnused();
  };
  material.addEventListener('dispose', dispose);
  return material;
}

/**
 * Calibrated physical laboratory materials for AgX + obsidian studio IBL:
 * 24k OFHC brushed gold, electroplated copper, machined stainless/aluminum,
 * satin FR-4 solder masks with exposed ENIG copper, and crystalline silicon.
 * Physics constants remain sealed in data/reference-library/*.json.
 */
export const MAT = {
  // Bay 1 — quantum cryostat
  brushedGold: applyProceduralPbr(
    new THREE.MeshPhysicalMaterial({ color: 0xd8b048, metalness: 0.94, roughness: 0.26, anisotropy: 0.48, anisotropyRotation: 0.2 }),
    'gold'
  ),
  goldPolished: applyProceduralPbr(
    new THREE.MeshPhysicalMaterial({ color: 0xd8b048, metalness: 0.97, roughness: 0.14, anisotropy: 0.25 }),
    'gold'
  ),
  ofhcCopper: applyProceduralPbr(
    new THREE.MeshPhysicalMaterial({ color: 0xc4733b, metalness: 0.95, roughness: 0.28, anisotropy: 0.36 }),
    'copper'
  ),
  braidedStrap: applyProceduralPbr(
    new THREE.MeshPhysicalMaterial({ color: 0x8f7149, metalness: 0.84, roughness: 0.48, anisotropy: 0.35 }),
    'brass'
  ),
  niobiumSilver: new THREE.MeshStandardMaterial({ color: 0xb2bac5, metalness: 0.92, roughness: 0.26 }),
  sapphireDie: applyProceduralPbr(
    new THREE.MeshPhysicalMaterial({ color: 0x0f131b, metalness: 0, transmission: 0.85, ior: 1.76, roughness: 0.08, clearcoat: 0.82, clearcoatRoughness: 0.09 }),
    'sapphire'
  ),
  braidedCoax: applyProceduralPbr(
    new THREE.MeshPhysicalMaterial({ color: 0xaab3be, metalness: 0.88, roughness: 0.36, anisotropy: 0.42 }),
    'aluminum'
  ),
  stainless: applyProceduralPbr(
    new THREE.MeshPhysicalMaterial({ color: 0xaab3be, metalness: 0.92, roughness: 0.28, anisotropy: 0.46 }),
    'aluminum'
  ),
  matteSteel: applyProceduralPbr(
    new THREE.MeshStandardMaterial({ color: 0x565c66, metalness: 0.78, roughness: 0.5 }),
    'aluminum'
  ),
  vacuumShroud: applyProceduralPbr(
    new THREE.MeshStandardMaterial({ color: 0x353b44, metalness: 0.74, roughness: 0.42 }),
    'aluminum'
  ),
  // Bay 2 — silicon foundry (calibrated foundry layer materials)
  waferDark: applyProceduralPbr(
    new THREE.MeshPhysicalMaterial({
      color: 0x262d38,
      metalness: 0.86,
      roughness: 0.16,
      clearcoat: 0.72,
      clearcoatRoughness: 0.12,
      iridescence: 0.32,
      iridescenceThicknessRange: [130, 320],
    }),
    'silicon'
  ),
  siliconDie: applyProceduralPbr(
    new THREE.MeshPhysicalMaterial({
      color: 0x1e242e,
      metalness: 0.68,
      roughness: 0.13,
      clearcoat: 0.72,
      clearcoatRoughness: 0.12,
      iridescence: 0.32,
      iridescenceThicknessRange: [130, 320],
    }),
    'silicon'
  ),
  psub: new THREE.MeshStandardMaterial({ color: 0x3d4450, metalness: 0.3, roughness: 0.5 }),
  nwell: new THREE.MeshStandardMaterial({ color: 0x6a6a3f, metalness: 0.35, roughness: 0.45 }),
  polyGate: new THREE.MeshStandardMaterial({ color: 0x8a3f38, metalness: 0.3, roughness: 0.5 }),
  li1Tungsten: new THREE.MeshStandardMaterial({ color: 0x8f949c, metalness: 0.8, roughness: 0.35 }),
  met1Blue: new THREE.MeshStandardMaterial({ color: 0x3d6a8a, metalness: 0.82, roughness: 0.28 }),
  met2Copper: applyProceduralPbr(
    new THREE.MeshPhysicalMaterial({ color: 0xc4733b, metalness: 0.94, roughness: 0.26, anisotropy: 0.32 }),
    'copper'
  ),
  met3Gold: applyProceduralPbr(
    new THREE.MeshPhysicalMaterial({ color: 0xd8b048, metalness: 0.94, roughness: 0.22, anisotropy: 0.34 }),
    'gold'
  ),
  sio2Glass: applyProceduralPbr(
    new THREE.MeshPhysicalMaterial({ color: 0xaebfcf, transparent: true, opacity: 0.22, roughness: 0.06, metalness: 0, transmission: 0.7 }),
    'glass'
  ),
  viaMetal: new THREE.MeshStandardMaterial({ color: 0xaab3be, metalness: 0.9, roughness: 0.28 }),
  // Bay 3 — PCB & packaging
  pcbGreen: applyProceduralPbr(
    new THREE.MeshPhysicalMaterial({ color: 0x0c442a, metalness: 0.08, roughness: 0.54, clearcoat: 0.42, clearcoatRoughness: 0.28 }),
    'fr4-green'
  ),
  pcbBlack: applyProceduralPbr(
    new THREE.MeshPhysicalMaterial({ color: 0x11151b, metalness: 0.1, roughness: 0.52, clearcoat: 0.42, clearcoatRoughness: 0.28 }),
    'fr4-black'
  ),
  enigGold: applyProceduralPbr(
    new THREE.MeshPhysicalMaterial({ color: 0xd8b048, metalness: 0.96, roughness: 0.14, anisotropy: 0.25 }),
    'gold'
  ),
  bgaSolder: new THREE.MeshStandardMaterial({ color: 0xbac2cb, metalness: 0.88, roughness: 0.24 }),
  epoxyDie: new THREE.MeshStandardMaterial({ color: 0x1c2129, metalness: 0.28, roughness: 0.48 }),
  interposerGrey: new THREE.MeshStandardMaterial({ color: 0x464e59, metalness: 0.52, roughness: 0.38 }),
  aluHeatSpreader: applyProceduralPbr(
    new THREE.MeshPhysicalMaterial({ color: 0xaab3be, metalness: 0.84, roughness: 0.34, anisotropy: 0.55 }),
    'aluminum'
  ),
  copper: applyProceduralPbr(
    new THREE.MeshPhysicalMaterial({ color: 0xc4733b, metalness: 0.95, roughness: 0.24, anisotropy: 0.34 }),
    'copper'
  ),
  aluminium: applyProceduralPbr(
    new THREE.MeshPhysicalMaterial({ color: 0xaab3be, metalness: 0.94, roughness: 0.24, anisotropy: 0.45 }),
    'aluminum'
  ),
  // Bench & environment
  opticalBench: applyProceduralPbr(
    new THREE.MeshStandardMaterial({ color: 0x171a20, metalness: 0.56, roughness: 0.82 }),
    'aluminum'
  ),
  esdMat: new THREE.MeshStandardMaterial({ color: 0x1c2026, metalness: 0.1, roughness: 0.88 }),
  floor: new THREE.MeshStandardMaterial({ color: 0x101319, roughness: 0.92, metalness: 0.1 }),
  plasticDark: new THREE.MeshStandardMaterial({ color: 0x181c24, metalness: 0.35, roughness: 0.58 }),
  substrate: new THREE.MeshStandardMaterial({ color: 0x12151c, metalness: 0.42, roughness: 0.34 }),
  glassShroud: applyProceduralPbr(
    new THREE.MeshPhysicalMaterial({
      color: 0xdde8f2,
      transparent: true,
      opacity: 0.14,
      roughness: 0.04,
      metalness: 0,
      transmission: 0.92,
      side: THREE.DoubleSide,
    }),
    'glass'
  ),
  dangerStripe: new THREE.MeshStandardMaterial({ color: 0xc9a227, metalness: 0.25, roughness: 0.55 }),
} as const;

function applyPresetToMaterial(material: THREE.Material, cfg: ReturnType<typeof getGraphicsPresetConfig>): void {
  if (material instanceof THREE.MeshStandardMaterial && typeof material.userData.baseNormalScale === 'number') {
    material.normalScale.setScalar(material.userData.baseNormalScale * cfg.normalScaleFactor);
  }
  if (material instanceof THREE.MeshPhysicalMaterial) {
    let needsUpdate = false;
    if (typeof material.userData.baseTransmission === 'number' && material.userData.baseTransmission > 0) {
      const nextTransmission = cfg.transmission ? material.userData.baseTransmission : 0;
      const nextOpacity = cfg.transmission
        ? (material.userData.baseOpacity ?? material.opacity)
        : Math.max(material.userData.baseOpacity ?? 0.24, 0.24);
      const nextTransparent = cfg.transmission ? Boolean(material.userData.baseTransparent) : true;
      if (material.transmission !== nextTransmission) {
        material.transmission = nextTransmission;
        needsUpdate = true;
      }
      if (material.transparent !== nextTransparent) {
        material.transparent = nextTransparent;
        needsUpdate = true;
      }
      material.opacity = nextOpacity;
    }
    if (typeof material.userData.baseClearcoat === 'number') {
      material.clearcoat = material.userData.baseClearcoat * cfg.clearcoatScale;
    }
    if (typeof material.userData.baseIridescence === 'number') {
      material.iridescence = material.userData.baseIridescence * cfg.iridescenceScale;
    }
    if (typeof material.userData.baseAnisotropy === 'number') {
      const nextAnisotropy = material.userData.baseAnisotropy * cfg.clearcoatScale;
      if (material.anisotropy !== nextAnisotropy) {
        material.anisotropy = nextAnisotropy;
        needsUpdate = true;
      }
    }
    if (needsUpdate) material.needsUpdate = true;
  }
}

/**
 * Apply Universal Graphics Quality Preset rules to shared PBR materials and
 * any scene-owned MeshPhysicalMaterials (e.g. UHV glass viewports) without
 * detaching the shared wp72: procedural texture maps.
 */
export function applyGraphicsMaterialTier(level: 'ultra' | 'high' | 'medium' | 'low', scene?: THREE.Scene): void {
  const cfg = getGraphicsPresetConfig(level);
  const visited = new Set<THREE.Material>();
  for (const mat of Object.values(MAT)) {
    visited.add(mat);
    applyPresetToMaterial(mat, cfg);
  }
  if (scene) {
    scene.traverse((obj) => {
      const mesh = obj as THREE.Mesh;
      if (!mesh.isMesh || !mesh.material) return;
      const mats = Array.isArray(mesh.material) ? mesh.material : [mesh.material];
      for (const mat of mats) {
        if (visited.has(mat)) continue;
        visited.add(mat);
        applyPresetToMaterial(mat, cfg);
      }
    });
  }
}

/** Dispose helper for bay rebuilds (mode switches). */
export function disposeGroup(group: THREE.Group): void {
  group.traverse((obj) => {
    const mesh = obj as THREE.Mesh;
    if (mesh.geometry) mesh.geometry.dispose();
    // Shared MAT instances are intentionally not disposed.
  });
}

/** Anodized-aluminum optical breadboard texture: matte slate with M6 hole grid. */
export function makeBreadboardTexture(): THREE.CanvasTexture {
  const canvas = document.createElement('canvas');
  canvas.width = 512;
  canvas.height = 512;
  const ctx = canvas.getContext('2d')!;
  ctx.fillStyle = '#171a20';
  ctx.fillRect(0, 0, 512, 512);
  // Seeded machining noise, fixed across calls.
  let seed = 72;
  const random = () => {
    seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
    return seed / 0x100000000;
  };
  for (let i = 0; i < 900; i++) {
    ctx.fillStyle = `rgba(255,255,255,${0.008 + random() * 0.012})`;
    ctx.fillRect(random() * 512, random() * 512, 1.5, 1.5);
  }
  // M6 tapped hole grid on 25 mm centers — 8 holes per tile edge.
  for (let x = 32; x < 512; x += 64) {
    for (let y = 32; y < 512; y += 64) {
      ctx.beginPath();
      ctx.arc(x, y, 5.5, 0, Math.PI * 2);
      ctx.fillStyle = '#0b0d11';
      ctx.fill();
      ctx.beginPath();
      ctx.arc(x - 1.5, y - 1.5, 2.2, 0, Math.PI * 2);
      ctx.fillStyle = 'rgba(150,165,185,0.20)';
      ctx.fill();
    }
  }
  const tex = new THREE.CanvasTexture(canvas);
  tex.wrapS = THREE.RepeatWrapping;
  tex.wrapT = THREE.RepeatWrapping;
  tex.colorSpace = THREE.SRGBColorSpace;
  tex.anisotropy = currentAnisotropy;
  activeTextures.add(tex);
  const origDispose = tex.dispose.bind(tex);
  tex.dispose = () => {
    activeTextures.delete(tex);
    origDispose();
  };
  return tex;
}
