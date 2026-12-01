import * as THREE from 'three';
import type { MaterialParams } from './rigSpec.mjs';
import { applyProceduralPbr, type PbrSurface } from '../materials.js';

const cache = new Map<string, THREE.Material>();

function surfaceFor(label: string): PbrSurface | undefined {
  if (label.startsWith('stage-') || /^(qubit-pads|jj-markers|mzi-coupler|cryo-flange-gold|cryo-sma-gold|cryo-strap-brass)$/.test(label)) return 'gold';
  if (/^(canister|coax-lines|support-rods|uhv-chamber|optical-table|cpw-resonators|cf-flange-steel|mzi-ferrule-steel)$/.test(label)) return 'aluminum';
  if (label === 'thermal-straps') return 'copper';
  if (label === 'transmon-substrate') return 'sapphire';
  if (/^(mzi-substrate|mzi-waveguides)$/.test(label)) return 'silicon';
  return undefined;
}

function key(p: MaterialParams): string {
  return `${p.colorHex}|${p.metalness}|${p.roughness}|${p.clearcoat}|${surfaceFor(p.label) ?? ''}`;
}

/** Studio-reflective PBR material derived from cad-specs 03 material strings. */
export function materialFor(p: MaterialParams): THREE.MeshStandardMaterial {
  const k = key(p);
  const hit = cache.get(k);
  if (hit) return hit as THREE.MeshStandardMaterial;
  const surface = surfaceFor(p.label);
  const usePhysical = p.clearcoat > 0 || surface === 'gold' || surface === 'copper' || surface === 'sapphire';
  const mat = usePhysical
    ? new THREE.MeshPhysicalMaterial({
        color: p.colorHex,
        metalness: p.metalness,
        roughness: p.roughness,
        clearcoat: p.clearcoat > 0 ? p.clearcoat : surface === 'gold' ? 0.35 : surface === 'copper' ? 0.22 : 0.6,
        clearcoatRoughness: Math.max(0.05, p.roughness * 0.65),
        envMapIntensity: surface === 'gold' || surface === 'copper' ? 1.35 : 1.15,
      })
    : new THREE.MeshStandardMaterial({
        color: p.colorHex,
        metalness: p.metalness,
        roughness: p.roughness,
        envMapIntensity: 1.1,
      });

  if (surface === 'sapphire' && mat instanceof THREE.MeshPhysicalMaterial) {
    mat.transmission = 0.78;
    mat.ior = 1.76;
  }
  if (surface) applyProceduralPbr(mat, surface);
  mat.name = p.label;
  mat.userData.opticalModel = 'SIMULATED_OPTICAL_VISUAL';
  cache.set(k, mat);
  return mat as THREE.MeshStandardMaterial;
}

/** Emissive variant for waveguide/atom/attenuator presentation (hue spec-parsed). */
export function emissiveMaterialFor(p: MaterialParams, emissiveIntensity: number): THREE.MeshStandardMaterial {
  const k = `${key(p)}|e${emissiveIntensity}`;
  const hit = cache.get(k);
  if (hit) return hit as THREE.MeshStandardMaterial;
  const mat = new THREE.MeshStandardMaterial({
    color: p.colorHex,
    emissive: p.colorHex,
    emissiveIntensity,
    metalness: Math.min(p.metalness, 0.3),
    roughness: Math.max(p.roughness, 0.3),
  });
  mat.name = `${p.label}-emissive`;
  cache.set(k, mat);
  return mat;
}

/** Translucent beam/viewport material (hues from parsed spec values). */
export function beamMaterialFor(colorHex: number, opacity: number, name: string): THREE.MeshBasicMaterial {
  const k = `beam|${colorHex}|${opacity}`;
  const hit = cache.get(k);
  if (hit) return hit as THREE.MeshBasicMaterial;
  const mat = new THREE.MeshBasicMaterial({
    color: colorHex,
    transparent: true,
    opacity,
    side: THREE.DoubleSide,
    depthWrite: false,
  });
  mat.name = name;
  cache.set(k, mat);
  return mat;
}

/** Anti-reflective optical glass for MZI silica cladding & UHV borosilicate viewports. */
export function opticalGlassMaterial(name: string, ior: number, opacity: number, tintHex = 0xddecf8): THREE.MeshPhysicalMaterial {
  const k = `glass|${name}|${ior}|${opacity}|${tintHex}`;
  const hit = cache.get(k);
  if (hit) return hit as THREE.MeshPhysicalMaterial;
  const mat = new THREE.MeshPhysicalMaterial({
    color: tintHex,
    metalness: 0,
    roughness: 0.05,
    ior,
    clearcoat: 0.92,
    clearcoatRoughness: 0.05,
    reflectivity: 0.9,
    transparent: true,
    opacity,
    transmission: 0,
    side: THREE.DoubleSide,
    depthWrite: false,
    envMapIntensity: 1.4,
  });
  mat.name = name;
  mat.userData.baseTransmission = 0.85;
  mat.userData.baseClearcoat = 0.92;
  mat.userData.baseOpacity = opacity;
  mat.userData.baseTransparent = true;
  mat.userData.opticalModel = 'SIMULATED_OPTICAL_VISUAL';
  cache.set(k, mat);
  return mat;
}

/** Coherent travelling-wave optical shader for MZI waveguides and tweezer beam waist. */
export function createOpticalFieldShader(colorHex: number, name: string): THREE.ShaderMaterial {
  const color = new THREE.Color(colorHex);
  const mat = new THREE.ShaderMaterial({
    transparent: true,
    depthWrite: false,
    blending: THREE.AdditiveBlending,
    side: THREE.DoubleSide,
    uniforms: {
      uColor: { value: color },
      uTime: { value: 0 },
      uPhase: { value: 0 },
      uIntensity: { value: 0.45 },
    },
    vertexShader: `
      varying vec2 vUv;
      void main() {
        vUv = uv;
        gl_Position = projectionMatrix * modelViewMatrix * vec4(position, 1.0);
      }
    `,
    fragmentShader: `
      uniform vec3 uColor;
      uniform float uTime;
      uniform float uPhase;
      uniform float uIntensity;
      varying vec2 vUv;
      void main() {
        float wave = 0.55 + 0.45 * sin(vUv.x * 28.0 - uTime * 4.5 + uPhase);
        float radial = sin(vUv.y * 3.14159265);
        float envelope = sin(vUv.x * 3.14159265);
        float alpha = clamp(wave * radial * envelope * uIntensity, 0.0, 0.65);
        gl_FragColor = vec4(uColor * (0.9 + 0.4 * wave), alpha);
      }
    `,
  });
  mat.name = name;
  mat.userData.opticalModel = 'SIMULATED_OPTICAL_VISUAL';
  return mat;
}
