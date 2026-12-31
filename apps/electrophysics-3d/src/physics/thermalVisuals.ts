import * as THREE from 'three';
import { BLACKBODY_STOPS } from '../data/reference.js';
import { decodeEpwf, type EpwfDecoded } from '../desktop/binaryFrame.js';

/**
 * Thermal-camera shader: computed temperature → Planck/CIE blackbody RGB.
 * The colour ramp anchors are the verified stops from
 * 06_failure_physics_thresholds.json (300 K → 2500 K), injected as uniforms.
 */
const STOP_DATA = BLACKBODY_STOPS; // [{tK, rgb}] — exact verified values

function makeThermalMaterial(): THREE.ShaderMaterial {
  const stops = STOP_DATA.map((s) => new THREE.Vector3(s.rgb[0] / 255, s.rgb[1] / 255, s.rgb[2] / 255));
  return new THREE.ShaderMaterial({
    uniforms: {
      uTempK: { value: 300 },
      uStops: { value: stops },
      uStopsT: { value: STOP_DATA.map((s) => s.tK) },
    },
    vertexShader: /* glsl */ `
      varying vec2 vUv;
      void main() {
        vUv = uv;
        gl_Position = projectionMatrix * modelViewMatrix * vec4(position, 1.0);
      }
    `,
    fragmentShader: /* glsl */ `
      uniform float uTempK;
      uniform vec3 uStops[7];
      uniform float uStopsT[7];
      varying vec2 vUv;
      vec3 blackbody(float tK) {
        if (tK <= uStopsT[0]) return uStops[0];
        for (int i = 0; i < 6; i++) {
          float a = uStopsT[i];
          float b = uStopsT[i + 1];
          if (tK >= a && tK <= b) {
            float f = (tK - a) / (b - a);
            return mix(uStops[i], uStops[i + 1], f);
          }
        }
        return uStops[6];
      }
      void main() {
        vec3 c = blackbody(uTempK);
        // faint scanline grid for the thermal-camera look
        float grid = step(0.97, fract(vUv.x * 24.0)) + step(0.97, fract(vUv.y * 24.0));
        c += grid * 0.05;
        gl_FragColor = vec4(c, 1.0);
      }
    `,
  });
}

// ---------------------------------------------------------------------------
// TODO V3-097 — Live EPWF-Driven GLSL/WGSL Multiphysics Field Shaders
//   1. 3D Thermal Heatmap (Perceptually Uniform Inferno / Turbo, exact Kelvin SI)
//   2. EM |E| / |H| Vector Streamlines (V/m, A/m)
//   3. PDN Current-Density / IR-Drop Overlay (A/mm², mV)
//   4. Animated Fault Beacons (exact DRC/LVS/thermal-runaway x, y, z)
// ---------------------------------------------------------------------------

export type FieldShaderMode = 'thermal' | 'em_streamlines' | 'pdn_ir_drop' | 'fault_beacons';
export type ColormapKind = 'inferno' | 'turbo';

export interface EpwfFieldDecoded {
  raw: EpwfDecoded;
  channelIndex: number;
  values: Float32Array;
  minVal: number;
  maxVal: number;
}

export interface FieldLegendMetadata {
  mode: FieldShaderMode;
  colormap: ColormapKind;
  unit: 'K' | 'V/m' | 'A/m' | 'mV' | 'A/mm²' | 'severity';
  minVal: number;
  maxVal: number;
  stops: Array<{ t: number; value: number; hex: string }>;
}

const GLSL_COLORMAP_HELPERS = /* glsl */ `
  vec3 epInferno(float t) {
    float x = clamp(t, 0.0, 1.0);
    const vec3 c0 = vec3(0.0002, 0.0016, 0.0139);
    const vec3 c1 = vec3(0.2814, 0.0471, 0.4272);
    const vec3 c2 = vec3(0.6540, 0.1450, 0.3820);
    const vec3 c3 = vec3(0.9290, 0.4110, 0.1470);
    const vec3 c4 = vec3(0.9884, 0.9984, 0.6449);
    if (x < 0.25) return mix(c0, c1, x * 4.0);
    if (x < 0.50) return mix(c1, c2, (x - 0.25) * 4.0);
    if (x < 0.75) return mix(c2, c3, (x - 0.50) * 4.0);
    return mix(c3, c4, (x - 0.75) * 4.0);
  }
  vec3 epTurbo(float t) {
    float x = clamp(t, 0.0, 1.0);
    vec4 kRed = vec4(0.13572138, 4.61539260, -42.66032258, 132.13108234);
    vec4 kGreen = vec4(0.09140261, 2.19418839, 4.84296658, -14.18503333);
    vec4 kBlue = vec4(0.10667330, 12.64194608, -60.58204836, 110.36276771);
    vec2 kRed2 = vec2(-152.94239396, 59.28637943);
    vec2 kGreen2 = vec2(4.27729857, 2.82956604);
    vec2 kBlue2 = vec2(-89.90310912, 27.34824973);
    vec4 v4 = vec4(1.0, x, x * x, x * x * x);
    vec2 v2 = v4.zw * v4.z;
    return clamp(vec3(
      dot(v4, kRed) + dot(v2, kRed2),
      dot(v4, kGreen) + dot(v2, kGreen2),
      dot(v4, kBlue) + dot(v2, kBlue2)
    ), 0.0, 1.0);
  }
  vec3 epSampleColormap(float t, float colormapId) {
    return colormapId < 0.5 ? epInferno(t) : epTurbo(t);
  }
`;

/** Matching WGSL shader sources for WebGPU backend readiness (zero runtime network fetch). */
export const MULTIPHYSICS_WGSL_SHADERS = Object.freeze({
  thermalHeatmap: /* wgsl */ `
struct FieldUniforms {
  mvp: mat4x4<f32>,
  minVal: f32,
  maxVal: f32,
  colormapId: f32,
  opacity: f32,
};
@group(0) @binding(0) var<uniform> u: FieldUniforms;
struct VsIn { @location(0) pos: vec3<f32>, @location(1) fieldVal: f32 };
struct VsOut { @builtin(position) clipPos: vec4<f32>, @location(0) fieldVal: f32 };
@vertex fn vs_main(v: VsIn) -> VsOut {
  var out: VsOut;
  out.clipPos = u.mvp * vec4<f32>(v.pos, 1.0);
  out.fieldVal = v.fieldVal;
  return out;
}
fn ep_inferno(t: f32) -> vec3<f32> {
  let x = clamp(t, 0.0, 1.0);
  let c0 = vec3<f32>(0.0002, 0.0016, 0.0139);
  let c1 = vec3<f32>(0.2814, 0.0471, 0.4272);
  let c2 = vec3<f32>(0.6540, 0.1450, 0.3820);
  let c3 = vec3<f32>(0.9290, 0.4110, 0.1470);
  let c4 = vec3<f32>(0.9884, 0.9984, 0.6449);
  if (x < 0.25) { return mix(c0, c1, x * 4.0); }
  if (x < 0.50) { return mix(c1, c2, (x - 0.25) * 4.0); }
  if (x < 0.75) { return mix(c2, c3, (x - 0.50) * 4.0); }
  return mix(c3, c4, (x - 0.75) * 4.0);
}
fn ep_turbo(t: f32) -> vec3<f32> {
  let x = clamp(t, 0.0, 1.0);
  let v4 = vec4<f32>(1.0, x, x * x, x * x * x);
  let v2 = v4.zw * v4.z;
  let r = dot(v4, vec4<f32>(0.13572138, 4.61539260, -42.66032258, 132.13108234)) + dot(v2, vec2<f32>(-152.94239396, 59.28637943));
  let g = dot(v4, vec4<f32>(0.09140261, 2.19418839, 4.84296658, -14.18503333)) + dot(v2, vec2<f32>(4.27729857, 2.82956604));
  let b = dot(v4, vec4<f32>(0.10667330, 12.64194608, -60.58204836, 110.36276771)) + dot(v2, vec2<f32>(-89.90310912, 27.34824973));
  return clamp(vec3<f32>(r, g, b), vec3<f32>(0.0), vec3<f32>(1.0));
}
@fragment fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
  let span = max(1e-9, u.maxVal - u.minVal);
  let t = clamp((in.fieldVal - u.minVal) / span, 0.0, 1.0);
  let rgb = select(ep_turbo(t), ep_inferno(t), u.colormapId < 0.5);
  return vec4<f32>(rgb, u.opacity);
}
`,
  emStreamlines: /* wgsl */ `
struct EmUniforms { minVal: f32, maxVal: f32, time: f32, _pad: f32 };
@group(0) @binding(0) var<uniform> u: EmUniforms;
@fragment fn fs_main(@location(0) uv: vec2<f32>, @location(1) mag: f32) -> @location(0) vec4<f32> {
  let t = clamp((mag - u.minVal) / max(1e-9, u.maxVal - u.minVal), 0.0, 1.0);
  let pulse = 0.55 + 0.45 * sin(uv.x * 16.0 - u.time * 4.0);
  return vec4<f32>(mix(vec3<f32>(0.1, 0.55, 0.95), vec3<f32>(1.0, 0.85, 0.25), t) * pulse, 0.85);
}
`,
  pdnIrDrop: /* wgsl */ `
struct PdnUniforms { minVal: f32, maxVal: f32, threshold: f32, _pad: f32 };
@group(0) @binding(0) var<uniform> u: PdnUniforms;
@fragment fn fs_main(@location(0) val: f32) -> @location(0) vec4<f32> {
  let t = clamp((val - u.minVal) / max(1e-9, u.maxVal - u.minVal), 0.0, 1.0);
  let base = mix(vec3<f32>(0.12, 0.72, 0.42), vec3<f32>(0.96, 0.22, 0.14), t);
  let warn = select(vec3<f32>(0.0), vec3<f32>(1.0, 0.95, 0.2), val >= u.threshold);
  return vec4<f32>(clamp(base + warn * 0.35, vec3<f32>(0.0), vec3<f32>(1.0)), 0.92);
}
`,
  faultBeacons: /* wgsl */ `
struct BeaconUniforms { time: f32, pulseHz: f32, _p0: f32, _p1: f32 };
@group(0) @binding(0) var<uniform> u: BeaconUniforms;
@fragment fn fs_main(@location(0) uv: vec2<f32>) -> @location(0) vec4<f32> {
  let r = length(uv - vec2<f32>(0.5));
  let wave = abs(sin((r * 6.0) - u.time * u.pulseHz * 6.2831853));
  let ring = smoothstep(0.08, 0.0, abs(r - 0.38)) + wave * 0.35;
  return vec4<f32>(1.0, 0.18, 0.16, clamp(ring, 0.0, 1.0));
}
`,
});

function sampleColormapJs(t: number, colormap: ColormapKind): [number, number, number] {
  const x = Math.max(0, Math.min(1, t));
  if (colormap === 'inferno') {
    const stops: Array<[number, number, number]> = [
      [0.0002, 0.0016, 0.0139],
      [0.2814, 0.0471, 0.4272],
      [0.6540, 0.1450, 0.3820],
      [0.9290, 0.4110, 0.1470],
      [0.9884, 0.9984, 0.6449],
    ];
    const scaled = x * 4;
    const idx = Math.min(3, Math.floor(scaled));
    const f = scaled - idx;
    return [
      stops[idx][0] + (stops[idx + 1][0] - stops[idx][0]) * f,
      stops[idx][1] + (stops[idx + 1][1] - stops[idx][1]) * f,
      stops[idx][2] + (stops[idx + 1][2] - stops[idx][2]) * f,
    ];
  }
  const r = 0.13572138 + 4.61539260 * x - 42.66032258 * x ** 2 + 132.13108234 * x ** 3 - 152.94239396 * x ** 4 + 59.28637943 * x ** 5;
  const g = 0.09140261 + 2.19418839 * x + 4.84296658 * x ** 2 - 14.18503333 * x ** 3 + 4.27729857 * x ** 4 + 2.82956604 * x ** 5;
  const b = 0.10667330 + 12.64194608 * x - 60.58204836 * x ** 2 + 110.36276771 * x ** 3 - 89.90310912 * x ** 4 + 27.34824973 * x ** 5;
  return [Math.max(0, Math.min(1, r)), Math.max(0, Math.min(1, g)), Math.max(0, Math.min(1, b))];
}

function rgbToHex(r: number, g: number, b: number): string {
  const ch = (v: number) => Math.round(Math.max(0, Math.min(1, v)) * 255).toString(16).padStart(2, '0');
  return `#${ch(r)}${ch(g)}${ch(b)}`;
}

/**
 * Decode an `EPWF` binary solver frame strictly fail-closed and extract exact
 * finite physical SI `[minVal, maxVal]` bounds for live shader uniforms.
 */
export function decodeEpwfFieldFrame(buffer: ArrayBuffer, channelIndex = 0): EpwfFieldDecoded {
  const raw = decodeEpwf(buffer);
  if (raw.numChannels === 0 || raw.numSamples === 0) {
    throw new Error('EPWF frame has zero channels or zero samples');
  }
  if (!Number.isInteger(channelIndex) || channelIndex < 0 || channelIndex >= raw.numChannels) {
    throw new RangeError(`EPWF channelIndex ${channelIndex} out of range [0, ${raw.numChannels - 1}]`);
  }
  const values = raw.channels[channelIndex];
  let minVal = Infinity;
  let maxVal = -Infinity;
  for (let i = 0; i < values.length; i++) {
    const v = values[i];
    if (!Number.isFinite(v)) {
      throw new Error(`EPWF field value at sample ${i} is non-finite (${v})`);
    }
    if (v < minVal) minVal = v;
    if (v > maxVal) maxVal = v;
  }
  return { raw, channelIndex, values, minVal, maxVal };
}

/** Build exact physical SI colorbar legend metadata matching active shader uniforms. */
export function buildFieldLegendMetadata(
  mode: FieldShaderMode,
  colormap: ColormapKind,
  minVal: number,
  maxVal: number,
  unitOverride?: FieldLegendMetadata['unit'],
): FieldLegendMetadata {
  if (!Number.isFinite(minVal) || !Number.isFinite(maxVal) || maxVal < minVal) {
    throw new RangeError(`Invalid legend bounds [${minVal}, ${maxVal}]`);
  }
  const unit: FieldLegendMetadata['unit'] =
    unitOverride ??
    (mode === 'thermal'
      ? 'K'
      : mode === 'em_streamlines'
        ? 'V/m'
        : mode === 'pdn_ir_drop'
          ? 'mV'
          : 'severity');
  const stops = [0, 0.25, 0.5, 0.75, 1.0].map((t) => {
    const [r, g, b] = sampleColormapJs(t, colormap);
    return { t, value: minVal + (maxVal - minVal) * t, hex: rgbToHex(r, g, b) };
  });
  return { mode, colormap, unit, minVal, maxVal, stops };
}

export function createThermalHeatmapMaterial(
  colormap: ColormapKind = 'inferno',
  minTempK = 300.0,
  maxTempK = 420.0,
): THREE.ShaderMaterial {
  return new THREE.ShaderMaterial({
    uniforms: {
      uMinVal: { value: minTempK },
      uMaxVal: { value: maxTempK },
      uColormap: { value: colormap === 'inferno' ? 0.0 : 1.0 },
      uOpacity: { value: 0.96 },
      uUseFieldTex: { value: 0.0 },
      uFieldTex: { value: null },
    },
    vertexShader: /* glsl */ `
      attribute float aFieldValue;
      varying float vFieldValue;
      varying vec2 vUv;
      void main() {
        vFieldValue = aFieldValue;
        vUv = uv;
        #ifdef USE_INSTANCING
          vec4 mvPos = modelViewMatrix * instanceMatrix * vec4(position, 1.0);
        #else
          vec4 mvPos = modelViewMatrix * vec4(position, 1.0);
        #endif
        gl_Position = projectionMatrix * mvPos;
      }
    `,
    fragmentShader: /* glsl */ `
      uniform float uMinVal;
      uniform float uMaxVal;
      uniform float uColormap;
      uniform float uOpacity;
      uniform float uUseFieldTex;
      uniform sampler2D uFieldTex;
      varying float vFieldValue;
      varying vec2 vUv;
      ${GLSL_COLORMAP_HELPERS}
      void main() {
        float val = uUseFieldTex > 0.5 ? texture2D(uFieldTex, vec2(vUv.x, 0.5)).r : vFieldValue;
        float t = clamp((val - uMinVal) / max(1e-6, uMaxVal - uMinVal), 0.0, 1.0);
        vec3 rgb = epSampleColormap(t, uColormap);
        gl_FragColor = vec4(rgb, uOpacity);
      }
    `,
  });
}

export function createEmStreamlineMaterial(minMag = 0.0, maxMag = 1000.0): THREE.ShaderMaterial {
  return new THREE.ShaderMaterial({
    transparent: true,
    depthWrite: false,
    uniforms: {
      uMinVal: { value: minMag },
      uMaxVal: { value: maxMag },
      uColormap: { value: 1.0 },
      uTime: { value: 0.0 },
      uDensity: { value: 1.0 },
    },
    vertexShader: /* glsl */ `
      attribute float aFieldValue;
      varying float vFieldValue;
      varying vec2 vUv;
      void main() {
        vFieldValue = aFieldValue;
        vUv = uv;
        #ifdef USE_INSTANCING
          gl_Position = projectionMatrix * modelViewMatrix * instanceMatrix * vec4(position, 1.0);
        #else
          gl_Position = projectionMatrix * modelViewMatrix * vec4(position, 1.0);
        #endif
      }
    `,
    fragmentShader: /* glsl */ `
      uniform float uMinVal;
      uniform float uMaxVal;
      uniform float uColormap;
      uniform float uTime;
      uniform float uDensity;
      varying float vFieldValue;
      varying vec2 vUv;
      ${GLSL_COLORMAP_HELPERS}
      void main() {
        float t = clamp((vFieldValue - uMinVal) / max(1e-6, uMaxVal - uMinVal), 0.0, 1.0);
        float wave = 0.5 + 0.5 * sin(vUv.x * 16.0 - uTime * 4.0);
        vec3 rgb = epSampleColormap(t, uColormap) * (0.55 + 0.45 * wave);
        gl_FragColor = vec4(rgb, clamp(0.85 * uDensity, 0.15, 0.95));
      }
    `,
  });
}

export function createPdnIrDropMaterial(
  minValMv = 0.0,
  maxValMv = 80.0,
  violationThresholdMv = 50.0,
): THREE.ShaderMaterial {
  return new THREE.ShaderMaterial({
    transparent: true,
    uniforms: {
      uMinVal: { value: minValMv },
      uMaxVal: { value: maxValMv },
      uColormap: { value: 0.0 },
      uViolationThreshold: { value: violationThresholdMv },
    },
    vertexShader: /* glsl */ `
      attribute float aFieldValue;
      varying float vFieldValue;
      void main() {
        vFieldValue = aFieldValue;
        #ifdef USE_INSTANCING
          gl_Position = projectionMatrix * modelViewMatrix * instanceMatrix * vec4(position, 1.0);
        #else
          gl_Position = projectionMatrix * modelViewMatrix * vec4(position, 1.0);
        #endif
      }
    `,
    fragmentShader: /* glsl */ `
      uniform float uMinVal;
      uniform float uMaxVal;
      uniform float uViolationThreshold;
      varying float vFieldValue;
      void main() {
        float t = clamp((vFieldValue - uMinVal) / max(1e-6, uMaxVal - uMinVal), 0.0, 1.0);
        vec3 base = mix(vec3(0.10, 0.72, 0.40), vec3(0.95, 0.22, 0.15), t);
        float viol = step(uViolationThreshold, vFieldValue);
        vec3 rgb = mix(base, vec3(1.0, 0.92, 0.20), viol * 0.45);
        gl_FragColor = vec4(rgb, 0.92);
      }
    `,
  });
}

export function createFaultBeaconMaterial(): THREE.ShaderMaterial {
  return new THREE.ShaderMaterial({
    transparent: true,
    depthWrite: false,
    side: THREE.DoubleSide,
    uniforms: {
      uTime: { value: 0.0 },
      uPulseHz: { value: 1.5 },
      uMinVal: { value: 0.0 },
      uMaxVal: { value: 1.0 },
      uColormap: { value: 0.0 },
    },
    vertexShader: /* glsl */ `
      varying vec2 vUv;
      void main() {
        vUv = uv;
        gl_Position = projectionMatrix * modelViewMatrix * vec4(position, 1.0);
      }
    `,
    fragmentShader: /* glsl */ `
      uniform float uTime;
      uniform float uPulseHz;
      varying vec2 vUv;
      void main() {
        float r = length(vUv - vec2(0.5));
        float wave = abs(sin((r * 10.0) - uTime * uPulseHz * 6.2831853));
        float ring = smoothstep(0.08, 0.0, abs(r - 0.36)) + wave * 0.35 * step(r, 0.48);
        gl_FragColor = vec4(1.0, 0.18, 0.16, clamp(ring, 0.0, 1.0));
      }
    `,
  });
}

export interface ThermalEntry {
  mesh: THREE.Mesh;
  normalMaterial: THREE.Material;
  thermalMaterial: THREE.ShaderMaterial;
  getTempK: () => number;
}

/** Registry of meshes that participate in the thermal camera view. */
export class ThermalVisuals {
  private entries: ThermalEntry[] = [];
  viewOn = false;

  register(mesh: THREE.Mesh, getTempK: () => number): void {
    if (this.entries.some((e) => e.mesh === mesh)) return;
    this.entries.push({
      mesh,
      normalMaterial: mesh.material as THREE.Material,
      thermalMaterial: makeThermalMaterial(),
      getTempK,
    });
  }

  setView(on: boolean): void {
    this.viewOn = on;
    for (const e of this.entries) e.mesh.material = on ? e.thermalMaterial : e.normalMaterial;
  }

  update(): void {
    if (!this.viewOn) return;
    for (const e of this.entries) e.thermalMaterial.uniforms.uTempK.value = e.getTempK();
  }

  dispose(): void {
    for (const e of this.entries) e.thermalMaterial.dispose();
    this.entries = [];
  }
}

/** Live controller coordinating all 4 GLSL field shaders & EPWF DataTexture updates. */
export class MultiphysicsFieldController {
  readonly thermalMat: THREE.ShaderMaterial;
  readonly emMat: THREE.ShaderMaterial;
  readonly pdnMat: THREE.ShaderMaterial;
  readonly beaconMat: THREE.ShaderMaterial;
  private fieldTex: THREE.DataTexture | null = null;
  activeMode: FieldShaderMode = 'thermal';
  activeColormap: ColormapKind = 'inferno';
  legend: FieldLegendMetadata;

  constructor() {
    this.thermalMat = createThermalHeatmapMaterial('inferno', 300.0, 420.0);
    this.emMat = createEmStreamlineMaterial(0.0, 1000.0);
    this.pdnMat = createPdnIrDropMaterial(0.0, 80.0, 50.0);
    this.beaconMat = createFaultBeaconMaterial();
    this.legend = buildFieldLegendMetadata('thermal', 'inferno', 300.0, 420.0);
  }

  activeMaterial(): THREE.ShaderMaterial {
    switch (this.activeMode) {
      case 'em_streamlines':
        return this.emMat;
      case 'pdn_ir_drop':
        return this.pdnMat;
      case 'fault_beacons':
        return this.beaconMat;
      case 'thermal':
      default:
        return this.thermalMat;
    }
  }

  applyEpwfFrame(
    buffer: ArrayBuffer,
    mode: FieldShaderMode = this.activeMode,
    colormap: ColormapKind = this.activeColormap,
    channelIndex = 0,
  ): FieldLegendMetadata {
    const decoded = decodeEpwfFieldFrame(buffer, channelIndex);
    this.activeMode = mode;
    this.activeColormap = colormap;

    if (this.fieldTex) this.fieldTex.dispose();
    const texData = new Float32Array(decoded.values.length * 4);
    for (let i = 0; i < decoded.values.length; i++) {
      texData[i * 4] = decoded.values[i];
      texData[i * 4 + 3] = 1.0;
    }
    this.fieldTex = new THREE.DataTexture(texData, decoded.values.length, 1, THREE.RGBAFormat, THREE.FloatType);
    this.fieldTex.needsUpdate = true;

    const cmapId = colormap === 'inferno' ? 0.0 : 1.0;
    const mat = this.activeMaterial();
    mat.uniforms.uMinVal.value = decoded.minVal;
    mat.uniforms.uMaxVal.value = decoded.maxVal;
    mat.uniforms.uColormap.value = cmapId;
    if (mode === 'thermal') {
      mat.uniforms.uFieldTex.value = this.fieldTex;
      mat.uniforms.uUseFieldTex.value = 0.0; // Use per-instance aFieldValue on InstancedCadBatcher
    }

    this.legend = buildFieldLegendMetadata(mode, colormap, decoded.minVal, decoded.maxVal);
    return this.legend;
  }

  tick(timeSec: number): void {
    this.emMat.uniforms.uTime.value = timeSec;
    this.beaconMat.uniforms.uTime.value = timeSec;
  }

  dispose(): void {
    this.fieldTex?.dispose();
    this.thermalMat.dispose();
    this.emMat.dispose();
    this.pdnMat.dispose();
    this.beaconMat.dispose();
  }
}

// ---------------------------------------------------------------------------
// WP-2.6 — forensic overlay: oxide-arc flash + char decal anchored at the
// KERNEL-REPORTED failing coordinates (forensicEvents bench mapping of the
// failing heat-grid cell). Created only from real threshold events; the
// layer self-disposes on forensic reset.
// ---------------------------------------------------------------------------

export interface BenchAnchor {
  x: number;
  y: number;
  z: number;
}

export interface ForensicOverlay {
  /** Oxide-arc flash: cold-white point light + brief spark burst at the anchor. */
  arcFlash(anchor: BenchAnchor): void;
  /** Charred decal burned onto the die plane at the anchor (persists). */
  charDecal(anchor: BenchAnchor): void;
  /** Dispose everything (forensic reset). */
  dispose(): void;
}

export function createForensicOverlay(scene: THREE.Scene): ForensicOverlay {
  const group = new THREE.Group();
  group.name = 'forensic-vfx';
  scene.add(group);
  const disposables: Array<THREE.Material | THREE.BufferGeometry | THREE.Texture> = [];
  const decals: THREE.Mesh[] = [];

  return {
    arcFlash(anchor) {
      // Point flash at the failing cell — brief, physics-triggered only.
      const light = new THREE.PointLight(0xbfdcff, 18, 6, 2);
      light.position.set(anchor.x, anchor.y + 0.25, anchor.z);
      group.add(light);
      // Spark burst: a small one-shot particle ring at the same coordinate.
      const sparkCount = 14;
      const positions = new Float32Array(sparkCount * 3);
      for (let i = 0; i < sparkCount; i++) {
        positions[i * 3] = anchor.x;
        positions[i * 3 + 1] = anchor.y + 0.05;
        positions[i * 3 + 2] = anchor.z;
      }
      const geo = new THREE.BufferGeometry();
      geo.setAttribute('position', new THREE.BufferAttribute(positions, 3));
      const mat = new THREE.PointsMaterial({ color: 0xdfe9ff, size: 0.06, transparent: true, opacity: 0.9, depthWrite: false });
      const sparks = new THREE.Points(geo, mat);
      sparks.frustumCulled = false;
      group.add(sparks);
      disposables.push(geo, mat);
      // 450 ms flash lifetime (mirrors the oracle bay's arc flash window).
      setTimeout(() => {
        group.remove(light);
        group.remove(sparks);
        light.dispose();
      }, 450);
    },

    charDecal(anchor) {
      // Charred burn mark on the die plane at the failing cell (persists
      // until forensic reset — real damage evidence, never decorative).
      const geo = new THREE.CircleGeometry(0.09, 20);
      const mat = new THREE.MeshStandardMaterial({
        color: 0x0d0d0f,
        roughness: 0.95,
        metalness: 0.0,
        transparent: true,
        opacity: 0.88,
      });
      const decal = new THREE.Mesh(geo, mat);
      decal.rotation.x = -Math.PI / 2;
      decal.position.set(anchor.x, anchor.y - 0.015, anchor.z);
      decal.name = 'forensic-char-decal';
      group.add(decal);
      decals.push(decal);
      disposables.push(geo, mat);
    },

    dispose() {
      for (const d of disposables) d.dispose();
      disposables.length = 0;
      decals.length = 0;
      scene.remove(group);
      group.clear();
    },
  };
}
