import * as THREE from 'three';
import { frameStore } from './solverFrame.mjs';
import { EffectComposer } from 'three/examples/jsm/postprocessing/EffectComposer.js';
import { RenderPass } from 'three/examples/jsm/postprocessing/RenderPass.js';
import { UnrealBloomPass } from 'three/examples/jsm/postprocessing/UnrealBloomPass.js';
import { OutputPass } from 'three/examples/jsm/postprocessing/OutputPass.js';
import { mountStudioEnvironment } from './studioEnv.js';
import { applyGraphicsMaterialTier } from '../bays/materials.js';
import {
  computePresetPixelRatio,
  getGraphicsPresetConfig,
  nextLowerPreset,
} from './graphicsPresets.mjs';
import { GOVERNOR_DEFAULTS, evaluateGovernorWindow } from './qualityGovernorPolicy.mjs';

export type QualityLevel = 'ultra' | 'high' | 'medium' | 'low';

export interface RendererBundle {
  renderer: THREE.WebGLRenderer;
  scene: THREE.Scene;
  camera: THREE.PerspectiveCamera;
  orthoCamera: THREE.OrthographicCamera;
  useOrtho: boolean;
  activeCamera: THREE.PerspectiveCamera | THREE.OrthographicCamera;
  composer: EffectComposer;
  bloomPass: UnrealBloomPass;
  setQuality: (level: QualityLevel) => void;
  quality: QualityLevel;
  render: (delta: number) => void;
  resize: () => void;
  dispose: () => void;
}

/**
 * Studio-grade PBR renderer tuned for Intel integrated graphics:
 *  - procedural softbox PMREM and a bounded studio cyclorama
 *  - subtle selective bloom (UnrealBloomPass, half resolution, low strength)
 *  - automatic quality degradation: pixel ratio → bloom → shadow maps
 */
export function createRenderer(container: HTMLElement): RendererBundle {
  const renderer = new THREE.WebGLRenderer({ antialias: true, powerPreference: 'high-performance' });
  const initialPixelRatio = computePresetPixelRatio('high', window.devicePixelRatio);
  renderer.setPixelRatio(initialPixelRatio);
  renderer.setSize(container.clientWidth, container.clientHeight);
  renderer.toneMapping = THREE.AgXToneMapping;
  renderer.toneMappingExposure = 1.2;
  renderer.shadowMap.enabled = true;
  renderer.shadowMap.type = THREE.PCFSoftShadowMap;
  renderer.domElement.style.display = 'block';
  container.appendChild(renderer.domElement);

  const scene = new THREE.Scene();
  scene.userData.toneMapping = renderer.toneMapping;
  const disposeStudio = mountStudioEnvironment(THREE, renderer, scene);

  const camera = new THREE.PerspectiveCamera(
    55,
    container.clientWidth / container.clientHeight,
    0.1,
    140
  );
  camera.position.set(0, 5.2, 16);
  camera.lookAt(0, 1.2, 0);

  const composer = new EffectComposer(renderer);
  const renderPass = new RenderPass(scene, camera);
  composer.addPass(renderPass);
  const bloomPass = new UnrealBloomPass(
    new THREE.Vector2(container.clientWidth * 0.5, container.clientHeight * 0.5),
    0.28, // low strength — HUD text is DOM, 3D labels stay crisp
    0.45,
    0.85
  );
  composer.addPass(bloomPass);
  const outputPass = new OutputPass();
  composer.addPass(outputPass);

  // Orthographic camera for CAD ortho views (O key toggle).
  const aspect = container.clientWidth / container.clientHeight;
  const orthoHeight = 14;
  const orthoCamera = new THREE.OrthographicCamera(
    (-orthoHeight * aspect) / 2, (orthoHeight * aspect) / 2,
    orthoHeight / 2, -orthoHeight / 2, 0.1, 140
  );
  orthoCamera.position.set(0, 5.2, 16);
  orthoCamera.lookAt(0, 1.2, 0);
  let useOrtho = false;

  let quality: QualityLevel = 'high';

  function applyQuality(level: QualityLevel): void {
    const cfg = getGraphicsPresetConfig(level);
    quality = level;
    const dpr = computePresetPixelRatio(level, window.devicePixelRatio);
    renderer.setPixelRatio(dpr);
    bloomPass.enabled = cfg.bloom;
    renderer.shadowMap.enabled = cfg.shadows;
    renderer.shadowMap.needsUpdate = true;
    composer.setPixelRatio(dpr);
    applyGraphicsMaterialTier(level, scene);
    // WP-1.5 / WP-7.2: publish active graphics preset & DPR on the frame surface.
    frameStore.setQuality(level, dpr);
  }

  function render(delta: number): void {
    const view = useOrtho ? orthoCamera : camera;
    if (bloomPass.enabled) {
      renderPass.camera = view;
      composer.render(delta);
    } else {
      renderer.render(scene, view);
    }
  }

  function resize(): void {
    const w = Math.max(1, container.clientWidth);
    const h = Math.max(1, container.clientHeight);
    renderer.setSize(w, h);
    composer.setSize(w, h);
    camera.aspect = w / h;
    camera.updateProjectionMatrix();
    const orthoAspect = w / h;
    orthoCamera.left = (-orthoHeight * orthoAspect) / 2;
    orthoCamera.right = (orthoHeight * orthoAspect) / 2;
    orthoCamera.updateProjectionMatrix();
  }

  function dispose(): void {
    sizeObserver.disconnect();
    disposeStudio();
    bloomPass.dispose();
    outputPass.dispose();
    composer.dispose();
    renderer.dispose();
    if (renderer.domElement.parentElement === container) {
      container.removeChild(renderer.domElement);
    }
  }

  const sizeObserver = new ResizeObserver(resize);
  sizeObserver.observe(container);
  frameStore.setQuality(quality, renderer.getPixelRatio());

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
    bloomPass,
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
