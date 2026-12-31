import * as THREE from 'three';
import { frameStore } from './solverFrame.mjs';
import { EffectComposer } from 'three/examples/jsm/postprocessing/EffectComposer.js';
import { RenderPass } from 'three/examples/jsm/postprocessing/RenderPass.js';
import { GTAOPass } from 'three/examples/jsm/postprocessing/GTAOPass.js';
import { UnrealBloomPass } from 'three/examples/jsm/postprocessing/UnrealBloomPass.js';
import { OutputPass } from 'three/examples/jsm/postprocessing/OutputPass.js';
import { mountStudioEnvironment } from './studioEnv.js';
import { applyGraphicsMaterialTier, configureMaterialAnisotropy } from '../bays/materials.js';
import {
  computePresetPixelRatio,
  getGraphicsPresetConfig,
  nextLowerPreset,
} from './graphicsPresets.mjs';
import { GOVERNOR_DEFAULTS, evaluateGovernorWindow } from './qualityGovernorPolicy.mjs';
import {
  InstancedCadBatcher,
  generateSiliconPcbStressScene,
  type BatchStatsSummary,
} from './instancedCadMesh.js';
import {
  MultiphysicsFieldController,
  type ColormapKind,
  type FieldLegendMetadata,
  type FieldShaderMode,
} from '../physics/thermalVisuals.js';

export type QualityLevel = 'ultra' | 'high' | 'medium' | 'low';

export interface EpViewportStatsBridge {
  getStats: () => {
    quality: QualityLevel;
    pixelRatio: number;
    shadows: boolean;
    bloom: boolean;
    ao: boolean;
    msaaSamples: number;
    shadowMapSize: number;
    lodDistanceScale: number;
    streamlineDensity: number;
    shaderDetail: number;
    webglDrawCalls: number;
    webglTriangles: number;
    batchStats: BatchStatsSummary | null;
    activeFieldMode: FieldShaderMode;
    activeColormap: ColormapKind;
    uniforms: { uMinVal: number; uMaxVal: number; uColormap: number };
    legend: FieldLegendMetadata;
  };
  setQualityTier: (level: QualityLevel) => void;
  ingestStressScene: (totalPolygons?: number) => BatchStatsSummary;
  applyEpwfFrame: (bytes: number[], mode?: FieldShaderMode, colormap?: ColormapKind) => FieldLegendMetadata;
  setFieldMode: (mode: FieldShaderMode, colormap?: ColormapKind) => FieldLegendMetadata;
  clearStressScene: () => void;
  renderNow: () => void;
}

declare global {
  interface Window {
    __epViewportStats?: EpViewportStatsBridge;
  }
}

export interface RendererBundle {
  renderer: THREE.WebGLRenderer;
  scene: THREE.Scene;
  camera: THREE.PerspectiveCamera;
  orthoCamera: THREE.OrthographicCamera;
  useOrtho: boolean;
  activeCamera: THREE.PerspectiveCamera | THREE.OrthographicCamera;
  composer: EffectComposer;
  gtaoPass: GTAOPass | null;
  bloomPass: UnrealBloomPass;
  fieldController: MultiphysicsFieldController;
  setQuality: (level: QualityLevel) => void;
  quality: QualityLevel;
  render: (delta: number) => void;
  resize: () => void;
  dispose: () => void;
}

function findStudioKeyLight(scene: THREE.Scene): THREE.DirectionalLight | null {
  const studio = scene.getObjectByName('studio-cyclorama');
  if (!studio) return null;
  for (const child of studio.children) {
    if (child instanceof THREE.DirectionalLight && child.castShadow) return child;
  }
  return null;
}

/**
 * Desktop-first studio PBR renderer with MSAA HalfFloat composer, GTAO
 * crevice shading, calibrated AgX exposure, and selective emissive bloom:
 *  - procedural high-contrast softbox PMREM and obsidian studio cyclorama
 *  - multisampled HalfFloat render target (4x MSAA on WebGL2)
 *  - GTAOPass crevice shading on High/Ultra (guarded on minimal WebGL contexts)
 *  - high-threshold UnrealBloomPass so only true emissives glow
 */
export function createRenderer(container: HTMLElement): RendererBundle {
  const width = Math.max(1, container.clientWidth);
  const height = Math.max(1, container.clientHeight);
  const renderer = new THREE.WebGLRenderer({ antialias: true, powerPreference: 'high-performance' });
  const initialPixelRatio = computePresetPixelRatio('high', window.devicePixelRatio);
  renderer.setPixelRatio(initialPixelRatio);
  renderer.setSize(width, height);
  renderer.toneMapping = THREE.AgXToneMapping;
  renderer.toneMappingExposure = 1.05;
  renderer.shadowMap.enabled = true;
  renderer.shadowMap.type = THREE.PCFSoftShadowMap;
  renderer.domElement.style.display = 'block';
  container.appendChild(renderer.domElement);

  // Maximize anisotropic texture filtering across cached procedural and canvas maps.
  configureMaterialAnisotropy(renderer.capabilities.getMaxAnisotropy());

  const scene = new THREE.Scene();
  scene.userData.toneMapping = renderer.toneMapping;
  const disposeStudio = mountStudioEnvironment(THREE, renderer, scene);
  const keyLight = findStudioKeyLight(scene);
  let activeShadowMapSize = keyLight ? keyLight.shadow.mapSize.x : 2048;

  const camera = new THREE.PerspectiveCamera(55, width / height, 0.1, 140);
  camera.position.set(0, 5.2, 16);
  camera.lookAt(0, 1.2, 0);

  // Orthographic camera for CAD ortho views (O key toggle).
  const aspect = width / height;
  const orthoHeight = 14;
  const orthoCamera = new THREE.OrthographicCamera(
    (-orthoHeight * aspect) / 2,
    (orthoHeight * aspect) / 2,
    orthoHeight / 2,
    -orthoHeight / 2,
    0.1,
    140
  );
  orthoCamera.position.set(0, 5.2, 16);
  orthoCamera.lookAt(0, 1.2, 0);
  let useOrtho = false;

  // Explicit multisampled HalfFloat target preserves crisp geometry edges through composer passes.
  const gl = renderer.getContext();
  const isWebGL2 = renderer.capabilities.isWebGL2;
  const hasDepthTexture = isWebGL2 || Boolean(gl.getExtension('WEBGL_depth_texture'));
  const msaaSamples = isWebGL2 ? Math.min(4, renderer.capabilities.maxSamples ?? 4) : 0;
  const composerTarget = new THREE.WebGLRenderTarget(
    Math.max(1, Math.floor(width * initialPixelRatio)),
    Math.max(1, Math.floor(height * initialPixelRatio)),
    {
      type: THREE.HalfFloatType,
      samples: msaaSamples,
    }
  );
  const composer = new EffectComposer(renderer, composerTarget);
  composer.setPixelRatio(initialPixelRatio);
  composer.setSize(width, height);

  const renderPass = new RenderPass(scene, camera);
  composer.addPass(renderPass);

  const aoWidth = (w: number) => Math.max(1, Math.floor(w * 0.5));
  const aoHeight = (h: number) => Math.max(1, Math.floor(h * 0.5));

  let gtaoPass: GTAOPass | null = null;
  if (hasDepthTexture) {
    try {
      const ao = new GTAOPass(scene, camera, aoWidth(width), aoHeight(height));
      ao.output = GTAOPass.OUTPUT.Default;
      ao.blendIntensity = 0.65;
      ao.updateGtaoMaterial({
        radius: 0.42,
        distanceExponent: 1.8,
        thickness: 1.2,
        samples: 8,
      });
      ao.updatePdMaterial({
        lumaPhi: 10,
        depthPhi: 2,
        normalPhi: 3,
      });
      ao.enabled = isWebGL2;
      composer.addPass(ao);
      ao.setSize(aoWidth(width), aoHeight(height));
      gtaoPass = ao;
    } catch {
      gtaoPass = null;
    }
  }

  // Threshold > 1.0 keeps specular metal highlights sharp while blooming true emissives only.
  const bloomPass = new UnrealBloomPass(
    new THREE.Vector2(Math.max(1, Math.floor(width * 0.5)), Math.max(1, Math.floor(height * 0.5))),
    0.18,
    0.35,
    1.15
  );
  composer.addPass(bloomPass);

  const outputPass = new OutputPass();
  composer.addPass(outputPass);

  let quality: QualityLevel = 'high';
  let stressBatcher: InstancedCadBatcher | null = null;
  const fieldController = new MultiphysicsFieldController();
  let lastRenderCalls = 0;
  let lastRenderTriangles = 0;

  function updateShadowResolution(level: QualityLevel): void {
    if (!keyLight) return;
    const targetSize = level === 'ultra'
      ? Math.min(4096, renderer.capabilities.maxTextureSize || 4096)
      : 2048;
    if (activeShadowMapSize !== targetSize) {
      activeShadowMapSize = targetSize;
      keyLight.shadow.mapSize.set(targetSize, targetSize);
      if (keyLight.shadow.map) {
        keyLight.shadow.map.dispose();
        keyLight.shadow.map = null;
      }
      renderer.shadowMap.needsUpdate = true;
    }
  }

  function applyQuality(level: QualityLevel): void {
    const cfg = getGraphicsPresetConfig(level);
    quality = level;
    const dpr = computePresetPixelRatio(level, window.devicePixelRatio);
    renderer.setPixelRatio(dpr);
    const w = Math.max(1, container.clientWidth);
    const h = Math.max(1, container.clientHeight);
    bloomPass.enabled = cfg.bloom;
    if (gtaoPass) {
      const enableAo = isWebGL2 && (level === 'ultra' || level === 'high');
      gtaoPass.enabled = enableAo;
      if (enableAo) {
        gtaoPass.updateGtaoMaterial({ samples: level === 'ultra' ? 12 : 8 });
      }
    }
    renderer.shadowMap.enabled = cfg.shadows;
    updateShadowResolution(level);
    renderer.shadowMap.needsUpdate = true;
    composer.setPixelRatio(dpr);
    composer.setSize(w, h);
    if (gtaoPass) gtaoPass.setSize(aoWidth(w), aoHeight(h));
    fieldController.emMat.uniforms.uDensity.value = cfg.streamlineDensity;
    if (stressBatcher) {
      stressBatcher.updateVisibility(useOrtho ? orthoCamera : camera, cfg.lodDistanceScale);
    }
    applyGraphicsMaterialTier(level, scene);
    frameStore.setQuality(level, dpr);
  }

  function render(delta: number): void {
    fieldController.tick(performance.now() * 0.001);
    const view = useOrtho ? orthoCamera : camera;
    if (stressBatcher) {
      const cfg = getGraphicsPresetConfig(quality);
      stressBatcher.updateVisibility(view, cfg.lodDistanceScale);
    }
    renderer.info.reset();
    if (bloomPass.enabled || gtaoPass?.enabled) {
      renderPass.camera = view;
      if (gtaoPass) gtaoPass.camera = view;
      composer.render(delta);
    } else {
      renderer.render(scene, view);
    }
    lastRenderCalls = renderer.info.render.calls;
    lastRenderTriangles = renderer.info.render.triangles;
  }

  function resize(): void {
    const w = Math.max(1, container.clientWidth);
    const h = Math.max(1, container.clientHeight);
    renderer.setSize(w, h);
    composer.setSize(w, h);
    if (gtaoPass) gtaoPass.setSize(aoWidth(w), aoHeight(h));
    camera.aspect = w / h;
    camera.updateProjectionMatrix();
    const orthoAspect = w / h;
    orthoCamera.left = (-orthoHeight * orthoAspect) / 2;
    orthoCamera.right = (orthoHeight * orthoAspect) / 2;
    orthoCamera.updateProjectionMatrix();
  }

  function dispose(): void {
    if (typeof window !== 'undefined' && window.__epViewportStats) {
      delete window.__epViewportStats;
    }
    if (stressBatcher) {
      scene.remove(stressBatcher.group);
      stressBatcher.dispose();
      stressBatcher = null;
    }
    fieldController.dispose();
    sizeObserver.disconnect();
    disposeStudio();
    if (gtaoPass) {
      gtaoPass.dispose();
      gtaoPass = null;
    }
    bloomPass.dispose();
    outputPass.dispose();
    composerTarget.dispose();
    composer.dispose();
    renderer.dispose();
    if (renderer.domElement.parentElement === container) {
      container.removeChild(renderer.domElement);
    }
  }

  const sizeObserver = new ResizeObserver(resize);
  sizeObserver.observe(container);
  frameStore.setQuality(quality, renderer.getPixelRatio());

  if (typeof window !== 'undefined') {
    window.__epViewportStats = {
      getStats() {
        const cfg = getGraphicsPresetConfig(quality);
        const mat = fieldController.activeMaterial();
        return {
          quality,
          pixelRatio: renderer.getPixelRatio(),
          shadows: renderer.shadowMap.enabled,
          bloom: bloomPass.enabled,
          ao: Boolean(gtaoPass?.enabled),
          msaaSamples,
          shadowMapSize: activeShadowMapSize,
          lodDistanceScale: cfg.lodDistanceScale,
          streamlineDensity: cfg.streamlineDensity,
          shaderDetail: cfg.shaderDetail,
          webglDrawCalls: lastRenderCalls,
          webglTriangles: lastRenderTriangles,
          batchStats: stressBatcher ? stressBatcher.getStats() : null,
          activeFieldMode: fieldController.activeMode,
          activeColormap: fieldController.activeColormap,
          uniforms: {
            uMinVal: Number(mat.uniforms.uMinVal?.value ?? 0),
            uMaxVal: Number(mat.uniforms.uMaxVal?.value ?? 0),
            uColormap: Number(mat.uniforms.uColormap?.value ?? 0),
          },
          legend: fieldController.legend,
        };
      },
      setQualityTier: applyQuality,
      ingestStressScene(totalPolygons = 100_000) {
        if (!stressBatcher) {
          stressBatcher = new InstancedCadBatcher('v3-097-stress-scene');
          scene.add(stressBatcher.group);
        }
        const records = generateSiliconPcbStressScene(totalPolygons);
        const stats = stressBatcher.ingest(records, fieldController.activeMaterial());
        const cfg = getGraphicsPresetConfig(quality);
        stressBatcher.updateVisibility(useOrtho ? orthoCamera : camera, cfg.lodDistanceScale);
        render(0.016);
        return stats;
      },
      applyEpwfFrame(bytes, mode = 'thermal', colormap = 'inferno') {
        const buf = new Uint8Array(bytes).buffer;
        const legend = fieldController.applyEpwfFrame(buf, mode, colormap, 0);
        if (stressBatcher) {
          stressBatcher.setMaterial(fieldController.activeMaterial());
          stressBatcher.applyFieldScalarRange(legend.minVal, legend.maxVal);
        }
        render(0.016);
        return legend;
      },
      setFieldMode(mode, colormap = fieldController.activeColormap) {
        fieldController.activeMode = mode;
        fieldController.activeColormap = colormap;
        const mat = fieldController.activeMaterial();
        if (mode === 'thermal' || mode === 'em_streamlines' || mode === 'pdn_ir_drop') {
          mat.uniforms.uColormap.value = colormap === 'inferno' ? 0.0 : 1.0;
        }
        if (stressBatcher) {
          stressBatcher.setMaterial(mat);
        }
        render(0.016);
        return fieldController.legend;
      },
      clearStressScene() {
        if (stressBatcher) {
          scene.remove(stressBatcher.group);
          stressBatcher.dispose();
          stressBatcher = null;
        }
        render(0.016);
      },
      renderNow() {
        render(0.016);
      },
    };
  }

  const bundle: RendererBundle = {
    renderer,
    scene,
    camera,
    orthoCamera,
    get useOrtho() {
      return useOrtho;
    },
    set useOrtho(v: boolean) {
      useOrtho = v;
    },
    get activeCamera() {
      return useOrtho ? orthoCamera : camera;
    },
    composer,
    gtaoPass,
    bloomPass,
    fieldController,
    get quality() {
      return quality;
    },
    setQuality: applyQuality,
    render,
    resize,
    dispose,
  };
  return bundle;
}

/**
 * FPS watchdog for integrated GPUs: if average FPS drops below thresholds for
 * a sustained window, step quality down (never back up, to avoid oscillation).
 */
export function createQualityGovernor(
  bundle: RendererBundle,
  onAutoStep?: (level: QualityLevel) => void
): (deltaMs: number) => void {
  const WARMUP_MS = GOVERNOR_DEFAULTS.warmupMs;
  const WINDOW_MS = GOVERNOR_DEFAULTS.windowMs;
  let lastObserved: QualityLevel = bundle.quality;
  let warmupUntil = performance.now() + WARMUP_MS;
  let windowStart = warmupUntil;
  let frames = 0;
  let slowWindows = 0;
  let degradedOnce = false;
  void nextLowerPreset;

  return (deltaMs: number) => {
    void deltaMs;
    const now = performance.now();
    const tabHidden = typeof document !== 'undefined' && document.hidden;

    if (tabHidden) {
      warmupUntil = now + WARMUP_MS;
      windowStart = warmupUntil;
      frames = 0;
      slowWindows = 0;
      return;
    }

    if (bundle.quality !== lastObserved) {
      lastObserved = bundle.quality;
      warmupUntil = now + WARMUP_MS;
      windowStart = warmupUntil;
      frames = 0;
      slowWindows = 0;
      degradedOnce = false;
      return;
    }

    if (now < warmupUntil) return;
    frames++;
    if (now - windowStart >= WINDOW_MS) {
      const fps = (frames * 1000) / Math.max(1, now - windowStart);
      frames = 0;
      windowStart = now;

      const decision = evaluateGovernorWindow({
        currentQuality: bundle.quality,
        measuredFps: fps,
        consecutiveSlowWindows: slowWindows,
        tabHidden: false,
        degradedOnce,
      });
      slowWindows = decision.consecutiveSlowWindows;

      if (decision.nextQuality) {
        if (decision.nextQuality === 'low') degradedOnce = true;
        bundle.setQuality(decision.nextQuality);
        lastObserved = decision.nextQuality;
        warmupUntil = now + WARMUP_MS;
        windowStart = warmupUntil;
        onAutoStep?.(decision.nextQuality);
      }
    }
  };
}
