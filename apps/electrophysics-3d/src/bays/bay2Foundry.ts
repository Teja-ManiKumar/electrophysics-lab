import * as THREE from 'three';
import { MAT } from './materials.js';
import { createBeveledSlab, createMachinedFlange, createSpringProbeNeedle, describeSpringProbe } from './cadGeometry.js';
import { Q4_PRIMITIVES } from '../data/reference.js';
import { parseSky130Spec } from './silicon/sky130Spec.mjs';
import { Sky130PolyCellViewer } from './silicon/sky130CellViewer.js';
import { attachDirectEditing, type SiliconEditController } from './silicon/directEditing.js';
import {
  DEFAULT_SILICON_VIEW_MODE,
  applyCameraPose,
  captureCameraPose,
  computeQ4CameraFrame,
  createProbeContactState,
  createQ4StageTransform,
  retargetProbeContact,
  stepProbeContact,
  validateSiliconViewMode,
} from './silicon/waferView.js';
import sky130CadSpecRaw from '../../../../data/cad-specs/01_sky130_primitives_geometry.json';

const probeMaterials = { stainless: MAT.stainless, gold: MAT.brushedGold, barrel: MAT.opticalBench };

export type SiliconViewMode = 'wafer' | 'q4-stack';

export interface SiliconViewState {
  mode: SiliconViewMode;
  q4Mounted: boolean;
  scaleTransform: {
    units: 'um';
    sceneUnitsPerUm: number;
    origin: readonly number[];
    verticalExaggeration: number;
    substrateClipUm: number;
    substrateTrueThicknessUm: number;
    source: string;
  };
  probeContactCount: number;
  savedCameraPose: boolean;
}

export interface ProbeContactTelemetry {
  id: number | string;
  kind: 'builtin' | 'user';
  targetId: string | null;
  x: number;
  y: number;
  z: number;
  contactY: number;
  contacted: boolean;
  springCompression: number;
  node: string | null;
  voltageV: number | null;
  frameId: number | null;
}

export const SKY130_LAYERS = [
  { key: 'substrate', name: 'Substrate', thickness: 0.22 },
  { key: 'nwell', name: 'nwell', thickness: 0.05 },
  { key: 'psub', name: 'psub', thickness: 0.05 },
  { key: 'diffusion', name: 'Diffusion', thickness: 0.05 },
  { key: 'poly', name: 'Poly', thickness: 0.05 },
  { key: 'li1', name: 'li1', thickness: 0.05 },
  { key: 'mcon', name: 'mcon', thickness: 0.07 },
  { key: 'met1', name: 'met1', thickness: 0.09 },
  { key: 'via', name: 'via', thickness: 0.07 },
  { key: 'met2', name: 'met2', thickness: 0.1 },
  { key: 'via2', name: 'via2', thickness: 0.07 },
  { key: 'met3', name: 'met3', thickness: 0.12 },
] as const;

export type LayerKey = (typeof SKY130_LAYERS)[number]['key'];

interface LayerRecord {
  key: LayerKey;
  name: string;
  group: THREE.Group;
  baseY: number;
  materials: THREE.MeshStandardMaterial[];
}

interface AnimatedProbeEntry {
  mesh: ReturnType<typeof createSpringProbeNeedle>;
  state: ReturnType<typeof createProbeContactState>;
  plungerBaseY: number;
  tipBaseY: number;
  baseDir: THREE.Vector3;
  contactTipLocal: THREE.Vector3;
  tipTotalLen: number;
}

interface LabRuntimeBridge {
  cameraRig?: {
    target: THREE.Vector3;
    goalTarget: THREE.Vector3;
    radius: number;
    goalRadius: number;
    azimuth: number;
    goalAzimuth: number;
    elevation: number;
    goalElevation: number;
  };
  store?: {
    get(): { activeTool?: string; placingKind?: string; pendingWireFrom?: string | null; probes?: Array<{ id: number; targetId: string }> };
    set(patch: Record<string, unknown>): void;
  };
  worldRef?: {
    current?: {
      bay4?: { group: THREE.Group };
      refreshHoverTargets?: () => void;
      setGhost?: (kind: string | null, pos: [number, number] | null) => void;
    };
  };
}

function labBridge(): LabRuntimeBridge | undefined {
  return typeof window !== 'undefined'
    ? (window as unknown as { __lab?: LabRuntimeBridge }).__lab
    : undefined;
}

export class Bay2Foundry {
  readonly group = new THREE.Group();
  /** WP-7.4 — separate visible root hosting the scale-matched Q4 Cell Stack (1 unit = 1 µm). */
  readonly q4Root = new THREE.Group();
  /** WP-3.4 / WP-7.4 — polygon-accurate SKY130A Q4 primitive stage. */
  readonly polyCellViewer: Sky130PolyCellViewer;
  readonly q4Transform: ReturnType<typeof createQ4StageTransform>;
  private viewMode: SiliconViewMode = DEFAULT_SILICON_VIEW_MODE;
  private viewListeners = new Set<(state: SiliconViewState) => void>();
  private savedWaferCamera: ReturnType<typeof captureCameraPose> = null;
  private savedWaferTool: { activeTool?: string; placingKind?: string; pendingWireFrom?: string | null } | null = null;
  private hiddenWaferChildren = new Map<THREE.Object3D, boolean>();
  private layers: LayerRecord[] = [];
  private primitiveCells: Array<{ cell: THREE.Group; label: THREE.Sprite | null }> = [];
  private peelT = 0;
  private peelGoal = 0;
  private crossDepthGoal: number = SKY130_LAYERS.length;
  private crossDepthT: number = SKY130_LAYERS.length;
  flowCurves: Array<{ id: string; curve: THREE.Curve<THREE.Vector3>; radix: 'binary' | 'q4' }> = [];
  editController: SiliconEditController | null = null;
  private builtinProbes: AnimatedProbeEntry[] = [];
  private probePinMeshes = new Map<number, AnimatedProbeEntry>();

  constructor() {
    this.buildWafer();
    this.buildStack();
    this.buildPrimitives();
    this.buildTransistorFins();
    this.buildProbePins();

    // WP-7.4: Q4 Cell Stack lives on its own separate root at declared 1 unit = 1 um
    // scale centered at (0, 0, 0). Detached & hidden in default Wafer Bench mode so
    // zero stray Q4 towers or Q4 picks exist on the wafer bench.
    this.polyCellViewer = new Sky130PolyCellViewer(parseSky130Spec(sky130CadSpecRaw));
    this.q4Transform = createQ4StageTransform(this.polyCellViewer.presentation);
    this.q4Root.name = 'q4-cell-stack-root';
    this.q4Root.position.set(this.q4Transform.origin[0], this.q4Transform.origin[1], this.q4Transform.origin[2]);
    this.q4Root.userData = {
      wp: 'WP-7.4',
      scaleTransform: this.q4Transform,
    };
    this.q4Root.add(this.polyCellViewer.group);
    this.q4Root.visible = false;
    this.polyCellViewer.group.visible = false;
    this.polyCellViewer.setInteractive(false);

    this.applyPeel(0, this.crossDepthGoal, true);
  }

  private buildWafer(): void {
    // Lower anodized stage plinth grounding the wafer chuck on the studio floor.
    const plinth = new THREE.Mesh(
      createBeveledSlab(7.8, 0.18, 5.6, 0.045),
      MAT.matteSteel
    );
    plinth.position.y = 0.09;
    plinth.receiveShadow = true;
    plinth.castShadow = true;
    plinth.name = 'wafer-stage-plinth';
    this.group.add(plinth);

    // Multi-tiered dark vacuum chuck base cylinder underneath the chamfered flange ring.
    const chuckBase = new THREE.Mesh(
      new THREE.CylinderGeometry(2.9, 3.04, 0.28, 48),
      MAT.opticalBench
    );
    chuckBase.position.y = 0.32;
    chuckBase.castShadow = true;
    chuckBase.receiveShadow = true;
    chuckBase.name = 'wafer-chuck-base';
    this.group.add(chuckBase);

    // Chamfered aluminum chuck rim flange with perimeter socket-head fasteners.
    const chuckRim = createMachinedFlange(3.04, 2.38, 0.14, 12);
    chuckRim.position.y = 0.48;
    chuckRim.name = 'wafer-chuck-flange';
    chuckRim.traverse((o) => {
      const m = o as THREE.Mesh;
      if (!m.isMesh) return;
      m.material = m.name === 'socket-head fasteners' ? MAT.matteSteel : MAT.stainless;
    });
    this.group.add(chuckRim);

    // Concentric machined vacuum groove rings on top of the chuck deck.
    for (const r of [2.66, 2.82]) {
      const groove = new THREE.Mesh(
        new THREE.TorusGeometry(r, 0.014, 8, 48),
        MAT.brushedGold
      );
      groove.rotation.x = Math.PI / 2;
      groove.position.y = 0.552;
      groove.name = 'wafer-vacuum-ring';
      this.group.add(groove);
    }

    const wafer = new THREE.Mesh(new THREE.CylinderGeometry(2.6, 2.6, 0.14, 64), MAT.waferDark);
    wafer.position.y = 0.62;
    wafer.castShadow = true;
    wafer.receiveShadow = true;
    wafer.name = 'wafer';
    this.group.add(wafer);
    const notch = new THREE.Mesh(new THREE.BoxGeometry(0.1, 0.14, 0.3), MAT.plasticDark);
    notch.position.set(-2.56, 0.62, 0);
    notch.name = 'wafer-notch';
    this.group.add(notch);
  }

  private materialForLayer(key: LayerKey): { mat: THREE.MeshStandardMaterial; kind: 'slab' | 'vias' } {
    switch (key) {
      case 'substrate':
        return { mat: MAT.substrate.clone(), kind: 'slab' };
      case 'nwell':
        return { mat: new THREE.MeshStandardMaterial({ color: 0x6a6a3f, transparent: true, opacity: 0.7, metalness: 0.25, roughness: 0.45 }), kind: 'slab' };
      case 'psub':
        return { mat: new THREE.MeshStandardMaterial({ color: 0x3d4450, transparent: true, opacity: 0.66, metalness: 0.25, roughness: 0.5 }), kind: 'slab' };
      case 'diffusion':
        return { mat: new THREE.MeshStandardMaterial({ color: 0x7a5a48, metalness: 0.35, roughness: 0.5 }), kind: 'slab' };
      case 'poly':
        return { mat: new THREE.MeshStandardMaterial({ color: 0x8a3f38, metalness: 0.4, roughness: 0.48 }), kind: 'slab' };
      case 'li1':
        return { mat: new THREE.MeshStandardMaterial({ color: 0x8f949c, metalness: 0.85, roughness: 0.3 }), kind: 'slab' };
      case 'mcon':
        return { mat: new THREE.MeshStandardMaterial({ color: 0x7c8496, metalness: 0.9, roughness: 0.3 }), kind: 'vias' };
      case 'met1':
        return { mat: new THREE.MeshStandardMaterial({ color: 0x3d6a8a, metalness: 0.95, roughness: 0.22 }), kind: 'slab' };
      case 'via':
        return { mat: new THREE.MeshStandardMaterial({ color: 0xbfc5cf, metalness: 0.95, roughness: 0.25 }), kind: 'vias' };
      case 'met2':
        return { mat: MAT.met2Copper.clone(), kind: 'slab' };
      case 'via2':
        return { mat: new THREE.MeshStandardMaterial({ color: 0xcdd3dd, metalness: 0.95, roughness: 0.25 }), kind: 'vias' };
      case 'met3':
        return { mat: MAT.met3Gold.clone(), kind: 'slab' };
    }
  }

  private buildStack(): void {
    const dieW = 4.2;
    const dieD = 2.9;
    let y = 0.7 + SKY130_LAYERS[0].thickness / 2;
    for (let i = 0; i < SKY130_LAYERS.length; i++) {
      const spec = SKY130_LAYERS[i];
      const { mat, kind } = this.materialForLayer(spec.key);
      const layerGroup = new THREE.Group();
      layerGroup.name = `layer-${spec.key}`;
      if (kind === 'slab') {
        const isBeveledMetal = spec.key === 'substrate' || spec.key === 'met1' || spec.key === 'met2' || spec.key === 'met3';
        const geometry = isBeveledMetal
          ? createBeveledSlab(dieW, spec.thickness, dieD, Math.min(0.022, spec.thickness * 0.22))
          : new THREE.BoxGeometry(dieW, spec.thickness, dieD);
        const slab = new THREE.Mesh(geometry, mat);
        if (spec.key === 'substrate') slab.name = 'beveled substrate';
        slab.castShadow = true;
        slab.receiveShadow = true;
        layerGroup.add(slab);
        if (spec.key.startsWith('met')) {
          const railMat = new THREE.MeshStandardMaterial({ color: 0x9aa2b2, metalness: 0.95, roughness: 0.3 });
          const rails = new THREE.InstancedMesh(new THREE.BoxGeometry(dieW * 0.94, spec.thickness * 0.35, 0.14), railMat, 7);
          const dummy = new THREE.Object3D();
          for (let r = 0; r < 7; r++) {
            dummy.position.set(0, 0, -dieD / 2 + 0.35 + r * ((dieD - 0.7) / 6));
            dummy.updateMatrix();
            rails.setMatrixAt(r, dummy.matrix);
          }
          layerGroup.add(rails);
        }
      } else {
        const cols = 16;
        const rows = 10;
        const vias = new THREE.InstancedMesh(new THREE.CylinderGeometry(0.045, 0.045, spec.thickness, 8), mat, cols * rows);
        const dummy = new THREE.Object3D();
        let v = 0;
        for (let cx = 0; cx < cols; cx++) {
          for (let cz = 0; cz < rows; cz++) {
            dummy.position.set(-dieW / 2 + 0.3 + cx * ((dieW - 0.6) / (cols - 1)), 0, -dieD / 2 + 0.28 + cz * ((dieD - 0.56) / (rows - 1)));
            dummy.updateMatrix();
            vias.setMatrixAt(v++, dummy.matrix);
          }
        }
        layerGroup.add(vias);
      }
      layerGroup.position.y = y;
      this.group.add(layerGroup);
      this.layers.push({ key: spec.key, name: spec.name, group: layerGroup, baseY: y, materials: [mat] });
      y += spec.thickness / 2 + (i + 1 < SKY130_LAYERS.length ? SKY130_LAYERS[i + 1].thickness / 2 : 0);
    }
    this.stackTopY = y;
    const met2 = this.layers.find((l) => l.key === 'met2')!;
    const met3 = this.layers.find((l) => l.key === 'met3')!;
    const railPts = (zOff: number, localY: number) =>
      new THREE.CatmullRomCurve3([
        new THREE.Vector3(-1.9, localY, zOff),
        new THREE.Vector3(-0.8, localY, zOff),
        new THREE.Vector3(0.3, localY, zOff),
        new THREE.Vector3(1.9, localY, zOff),
      ]);
    const vddCurve = railPts(-1.15, 0.08);
    const gndCurve = railPts(1.15, 0.1);
    this.flowCurves.push({ id: 'vdd-met2', curve: vddCurve, radix: 'q4' });
    this.flowCurves.push({ id: 'gnd-met3', curve: gndCurve, radix: 'q4' });
    for (const [fc, host] of [
      [this.flowCurves[0], met2],
      [this.flowCurves[1], met3],
    ] as const) {
      const tube = new THREE.Mesh(
        new THREE.TubeGeometry(fc.curve, 32, 0.03, 8, false),
        new THREE.MeshStandardMaterial({ color: 0xe6c15c, metalness: 1, roughness: 0.2, emissive: 0x6a5010, emissiveIntensity: 0.4 })
      );
      tube.castShadow = true;
      host.group.add(tube);
    }
  }

  setLayerOpacity(key: string, opacity: number): void {
    const layer = this.layers.find((l) => l.key === key);
    if (layer) {
      for (const mat of layer.materials) {
        mat.transparent = true;
        mat.opacity = Math.max(0.05, Math.min(1, opacity));
      }
    }
    this.polyCellViewer.setLayerOpacity(key, opacity);
  }

  setLayerVisibility(visible: Record<string, boolean>): void {
    for (const layer of this.layers) {
      const show = visible[layer.key] ?? true;
      layer.group.visible = show;
    }
    this.polyCellViewer.setLayerVisibility(visible);
  }

  getLayerOffsetY(key: LayerKey): number {
    const layer = this.layers.find((l) => l.key === key);
    return layer ? layer.group.position.y - layer.baseY : 0;
  }

  private stackTopY = 0;

  private buildPrimitives(): void {
    const met3 = this.layers.find((l) => l.key === 'met3')!;
    const polyFingersGroup = new THREE.Group();
    met3.group.add(polyFingersGroup);
    const met3Base = met3.baseY;
    const zTop = this.stackTopY + 0.08 - met3Base;
    const cells = [
      ...Q4_PRIMITIVES.map((p) => ({ name: p.cell_name, note: p.function, radix: 'q4' as const })),
      { name: 'binary_inv', note: 'binary inverter (radix-2 comparison)', radix: 'binary' as const },
      { name: 'binary_half_adder', note: 'binary half adder (radix-2 comparison)', radix: 'binary' as const },
    ];
    const cols = 3;
    for (let i = 0; i < cells.length; i++) {
      const cx = -1.35 + (i % cols) * 1.35;
      const cz = i < cols ? -0.72 : 0.72;
      const cell = new THREE.Group();
      const isQ4 = cells[i].radix === 'q4';
      const bodyMat = new THREE.MeshStandardMaterial({
        color: isQ4 ? 0xe6c15c : 0x9fd0ff,
        emissive: isQ4 ? 0x7a5c14 : 0x1c4a7a,
        emissiveIntensity: 0.5,
        metalness: 0.9,
        roughness: 0.3,
        transparent: true,
      });
      const body = new THREE.Mesh(createBeveledSlab(1.05, 0.07, 0.62, 0.015), bodyMat);
      body.castShadow = true;
      cell.add(body);
      const gateCount = i < 4 ? Q4_PRIMITIVES[i].gate_count : 6;
      const blocks = new THREE.InstancedMesh(
        new THREE.BoxGeometry(0.1, 0.05, 0.1),
        new THREE.MeshStandardMaterial({ color: 0x2a3342, metalness: 0.6, roughness: 0.4 }),
        gateCount
      );
      const dummy = new THREE.Object3D();
      for (let b = 0; b < gateCount; b++) {
        dummy.position.set(-0.42 + (b % 5) * 0.21, 0.06, b < 5 ? -0.14 : 0.14);
        dummy.updateMatrix();
        blocks.setMatrixAt(b, dummy.matrix);
      }
      cell.add(blocks);
      cell.position.set(cx, zTop + 0.04, cz);
      met3.group.add(cell);

      const fingers = new THREE.InstancedMesh(
        new THREE.BoxGeometry(0.06, 0.055, 0.5),
        new THREE.MeshStandardMaterial({ color: 0x8a3f38, metalness: 0.3, roughness: 0.5 }),
        Math.min(8, gateCount)
      );
      const liStub = new THREE.InstancedMesh(
        new THREE.BoxGeometry(0.1, 0.045, 0.08),
        new THREE.MeshStandardMaterial({ color: 0x8f949c, metalness: 0.8, roughness: 0.35 }),
        Math.min(8, gateCount)
      );
      const pad = new THREE.InstancedMesh(
        new THREE.BoxGeometry(0.12, 0.02, 0.12),
        new THREE.MeshStandardMaterial({ color: 0x3d6a8a, metalness: 0.8, roughness: 0.3 }),
        Math.min(8, gateCount)
      );
      const fd = new THREE.Object3D();
      for (let f = 0; f < Math.min(8, gateCount); f++) {
        const fx = -0.36 + f * 0.12;
        fd.position.set(fx, 0.055, 0);
        fd.rotation.set(0, 0, 0);
        fd.updateMatrix();
        fingers.setMatrixAt(f, fd.matrix);
        fd.position.set(fx, 0.085, 0.2);
        fd.updateMatrix();
        liStub.setMatrixAt(f, fd.matrix);
        fd.position.set(fx, 0.105, -0.18);
        fd.updateMatrix();
        pad.setMatrixAt(f, fd.matrix);
      }
      polyFingersGroup.add(fingers, liStub, pad);
      this.primitiveCells.push({ cell, label: null });
    }
  }

  private buildTransistorFins(): void {
    const finY = this.layers.find((l) => l.key === 'diffusion')!.baseY + 0.045;
    const fins = new THREE.InstancedMesh(
      new THREE.BoxGeometry(0.16, 0.06, 0.34),
      new THREE.MeshStandardMaterial({ color: 0x86755f, metalness: 0.4, roughness: 0.5 }),
      24
    );
    const dummy = new THREE.Object3D();
    let f = 0;
    for (let r = 0; r < 4; r++) {
      for (let c = 0; c < 6; c++) {
        dummy.position.set(-1.5 + c * 0.6, finY, -0.9 + r * 0.6);
        dummy.updateMatrix();
        fins.setMatrixAt(f++, dummy.matrix);
      }
    }
    fins.name = 'transistorFins';
    this.group.add(fins);
  }

  private applyProbeSpringVisual(entry: AnimatedProbeEntry): void {
    // Orient probe from barrel toward its bond-pad tip; approach offset moves cleanly along the tilt axis.
    const approachOffset = entry.state.currentY - entry.state.contactY;
    entry.mesh.quaternion.setFromUnitVectors(new THREE.Vector3(0, 1, 0), entry.baseDir);
    entry.mesh.position.set(
      entry.contactTipLocal.x - entry.baseDir.x * (entry.tipTotalLen + approachOffset),
      entry.contactTipLocal.y - entry.baseDir.y * (entry.tipTotalLen + approachOffset),
      entry.contactTipLocal.z - entry.baseDir.z * (entry.tipTotalLen + approachOffset)
    );
    const plunger = entry.mesh.getObjectByName('spring plunger');
    const tip = entry.mesh.getObjectByName('gold pogo tip');
    if (plunger) plunger.position.y = entry.plungerBaseY - entry.state.springCompression;
    if (tip) tip.position.y = entry.tipBaseY - entry.state.springCompression;
    entry.mesh.userData.probeContact = {
      contacted: entry.state.contacted,
      springCompression: entry.state.springCompression,
      contactY: entry.state.contactY,
      targetId: entry.state.targetId,
    };
  }

  private buildProbePins(): void {
    const met3 = this.layers.find((l) => l.key === 'met3')!;
    const padLocalY = this.stackTopY + 0.015 - met3.baseY;
    const padTopLocalY = padLocalY + 0.015;
    const tipLen = describeSpringProbe(1.0).tip;
    const tipTotalLen = 1.0 + tipLen;
    const tiltRad = (38 * Math.PI) / 180;
    const specs: Array<[string, number, number, number]> = [
      ['vdd-pad', -1.88, 0.0, 0xffc46b],
      ['vout-pad', 1.88, 0.28, 0x62d0ff],
      ['gnd-pad', 1.84, -0.68, 0xff6d8a],
    ];
    const padGeo = createBeveledSlab(0.32, 0.03, 0.32, 0.008);
    const baseGeo = createBeveledSlab(0.56, 0.24, 0.56, 0.032);
    const knobGeo = new THREE.CylinderGeometry(0.088, 0.088, 0.22, 16);
    const collarGeo = new THREE.CylinderGeometry(0.11, 0.11, 0.055, 16);
    const clampGeo = new THREE.CylinderGeometry(0.095, 0.095, 0.14, 16);
    const up = new THREE.Vector3(0, 1, 0);

    for (let i = 0; i < specs.length; i++) {
      const [padId, px, pz, color] = specs[i];
      const side = px < 0 ? -1 : 1;

      // Visible gold bond pad seated cleanly on top of the SKY130A met3 die perimeter.
      const bondPad = new THREE.Mesh(padGeo, MAT.goldPolished);
      bondPad.position.set(px, padLocalY, pz);
      bondPad.name = `bond-pad-${padId}`;
      bondPad.receiveShadow = true;
      met3.group.add(bondPad);

      // Single unified spring probe angled ~38 deg downward onto the bond pad center.
      const baseDir = new THREE.Vector3(-side * Math.sin(tiltRad), -Math.cos(tiltRad), 0).normalize();
      const contactTipLocal = new THREE.Vector3(px, padTopLocalY, pz);
      const probe = createSpringProbeNeedle(1.0, color, probeMaterials);
      probe.name = `probe-needle-${padId}`;
      const plunger = probe.getObjectByName('spring plunger');
      const tip = probe.getObjectByName('gold pogo tip');
      const state = createProbeContactState(`builtin-${i}`, padId, px, padTopLocalY, pz, { immediate: true });
      const entry: AnimatedProbeEntry = {
        mesh: probe,
        state,
        plungerBaseY: plunger ? plunger.position.y : 0.5,
        tipBaseY: tip ? tip.position.y : 1.0 + tipLen / 2,
        baseDir,
        contactTipLocal,
        tipTotalLen,
      };
      this.applyProbeSpringVisual(entry);
      met3.group.add(probe);
      this.builtinProbes.push(entry);

      // Mated micro-probe manipulator arm anchored OUTSIDE the 3.04 chuck rim on the plinth.
      const barrelWorld = new THREE.Vector3(
        contactTipLocal.x - baseDir.x * tipTotalLen,
        met3.baseY + contactTipLocal.y - baseDir.y * tipTotalLen,
        pz
      );
      const anchorX = side * 3.48;
      const anchorZ = pz;
      const columnH = barrelWorld.y - 0.18;

      const station = new THREE.Group();
      station.name = `probe-positioner-${padId}`;

      const dovetail = new THREE.Mesh(baseGeo, MAT.opticalBench);
      dovetail.position.set(anchorX, 0.30, anchorZ);
      dovetail.castShadow = true;
      dovetail.receiveShadow = true;
      station.add(dovetail);

      const post = new THREE.Mesh(new THREE.CylinderGeometry(0.11, 0.14, columnH, 16), MAT.stainless);
      post.position.set(anchorX, 0.18 + columnH * 0.5, anchorZ);
      post.castShadow = true;
      station.add(post);

      // Machined micrometer head + brass locking collar facing outward at turret top
      const knob = new THREE.Mesh(knobGeo, MAT.matteSteel);
      knob.rotation.z = Math.PI / 2;
      knob.position.set(anchorX + side * 0.24, barrelWorld.y - 0.04, anchorZ);
      const mCollar = new THREE.Mesh(collarGeo, MAT.brushedGold);
      mCollar.rotation.z = Math.PI / 2;
      mCollar.position.set(anchorX + side * 0.12, barrelWorld.y - 0.04, anchorZ);
      station.add(knob, mCollar);

      // Horizontal machined holder arm bridging turret column directly into the probe barrel socket
      const pStart = new THREE.Vector3(anchorX, barrelWorld.y, anchorZ);
      const span = pStart.distanceTo(barrelWorld);
      const arm = new THREE.Mesh(new THREE.CylinderGeometry(0.048, 0.062, span, 14), MAT.brushedGold);
      arm.position.copy(pStart).add(barrelWorld).multiplyScalar(0.5);
      arm.quaternion.setFromUnitVectors(up, barrelWorld.clone().sub(pStart).normalize());
      arm.castShadow = true;
      station.add(arm);

      // Knurled collet clamp sleeve aligned coaxially around the probe barrel base
      const clamp = new THREE.Mesh(clampGeo, MAT.stainless);
      clamp.position.copy(barrelWorld);
      clamp.quaternion.setFromUnitVectors(up, baseDir);
      station.add(clamp);

      this.group.add(station);
    }
  }

  /** WP-7.4: switch between Wafer Bench (default) and scale-matched Q4 Cell Stack. */
  setViewMode(nextMode: SiliconViewMode): SiliconViewState {
    const mode = validateSiliconViewMode(nextMode) as SiliconViewMode;
    if (mode === this.viewMode) return this.getViewState();

    const bridge = labBridge();
    const rig = bridge?.cameraRig;
    const world = bridge?.worldRef?.current;

    if (mode === 'q4-stack') {
      // Save wafer camera pose & active tool state before entering Q4 Cell Stack.
      if (rig) this.savedWaferCamera = captureCameraPose(rig);
      const st = bridge?.store?.get();
      if (st) {
        this.savedWaferTool = {
          activeTool: st.activeTool,
          placingKind: st.placingKind,
          pendingWireFrom: st.pendingWireFrom,
        };
      }
      world?.setGhost?.(null, null);

      // Hide all wafer bench children of bay2.group (preserving prior visibility flags).
      this.hiddenWaferChildren.clear();
      for (const child of this.group.children) {
        if (child === this.q4Root) continue;
        this.hiddenWaferChildren.set(child, child.visible);
        child.visible = false;
      }
      if (world?.bay4) world.bay4.group.visible = false;

      // Mount and activate the separate Q4 Cell Stack root at (0, 0, 0).
      if (this.q4Root.parent !== this.group) this.group.add(this.q4Root);
      this.q4Root.visible = true;
      this.polyCellViewer.group.visible = true;
      this.polyCellViewer.setInteractive(true);
      this.viewMode = 'q4-stack';

      // Frame camera onto the Q4 Cell Stack root.
      if (rig) {
        const frame = computeQ4CameraFrame(this.polyCellViewer.stageSpanUm.width, this.polyCellViewer.stageSpanUm.stackTop);
        applyCameraPose(rig, frame, true);
      }
    } else {
      // Detach and deactivate Q4 Cell Stack root so zero Q4 towers or picks remain on the wafer bench.
      this.polyCellViewer.setInteractive(false);
      this.polyCellViewer.group.visible = false;
      this.q4Root.visible = false;
      this.q4Root.removeFromParent();

      // Restore wafer bench children & bay4 exactly.
      for (const [child, wasVisible] of this.hiddenWaferChildren) {
        if (child.parent === this.group) child.visible = wasVisible;
      }
      this.hiddenWaferChildren.clear();
      if (world?.bay4) world.bay4.group.visible = true;
      this.viewMode = 'wafer';

      // Restore exact saved camera pose and tool state.
      if (rig && this.savedWaferCamera) {
        applyCameraPose(rig, this.savedWaferCamera, true);
      }
      if (bridge?.store && this.savedWaferTool) {
        bridge.store.set({
          activeTool: this.savedWaferTool.activeTool ?? 'select',
          placingKind: this.savedWaferTool.placingKind ?? 'nmos',
          pendingWireFrom: this.savedWaferTool.pendingWireFrom ?? null,
        });
      }
    }

    world?.refreshHoverTargets?.();
    const snap = this.getViewState();
    for (const fn of this.viewListeners) fn(snap);
    return snap;
  }

  getViewMode(): SiliconViewMode {
    return this.viewMode;
  }

  getViewState(): SiliconViewState {
    const contactedCount =
      this.builtinProbes.filter((p) => p.state.contacted).length +
      [...this.probePinMeshes.values()].filter((p) => p.state.contacted).length;
    return {
      mode: this.viewMode,
      q4Mounted: this.q4Root.parent === this.group && this.q4Root.visible,
      scaleTransform: this.q4Transform,
      probeContactCount: contactedCount,
      savedCameraPose: this.savedWaferCamera !== null,
    };
  }

  onViewModeChange(fn: (state: SiliconViewState) => void): () => void {
    this.viewListeners.add(fn);
    return () => this.viewListeners.delete(fn);
  }

  /** Live spring-loaded probe contact & solver-frame telemetry (built-in + user probes). */
  getProbeContactTelemetry(): ProbeContactTelemetry[] {
    const out: ProbeContactTelemetry[] = [];
    for (const entry of this.builtinProbes) {
      out.push({
        id: entry.state.id,
        kind: 'builtin',
        targetId: entry.state.targetId,
        x: entry.state.x,
        y: entry.state.currentY,
        z: entry.state.z,
        contactY: entry.state.contactY,
        contacted: entry.state.contacted,
        springCompression: Number(entry.state.springCompression.toFixed(6)),
        node: entry.state.targetId,
        voltageV: null,
        frameId: null,
      });
    }
    const storeProbes = labBridge()?.store?.get()?.probes ?? [];
    for (const [pid, entry] of this.probePinMeshes) {
      const frameSample = this.editController?.probeFrames.get(pid);
      const sp = storeProbes.find((p) => p.id === pid);
      out.push({
        id: pid,
        kind: 'user',
        targetId: sp?.targetId ?? entry.state.targetId,
        x: entry.state.x,
        y: entry.state.currentY,
        z: entry.state.z,
        contactY: entry.state.contactY,
        contacted: entry.state.contacted,
        springCompression: Number(entry.state.springCompression.toFixed(6)),
        node: frameSample?.node ?? null,
        voltageV: frameSample?.frameRead ? frameSample.value : null,
        frameId: frameSample?.frameRead ? frameSample.frameId : null,
      });
    }
    return out;
  }

  setPeelTargets(exploded: number, crossDepth: number): void {
    this.peelGoal = exploded;
    this.crossDepthGoal = crossDepth;
    this.polyCellViewer.setPeelTargets(exploded, crossDepth);
  }

  private applyPeel(exploded: number, crossDepth: number, instant = false): void {
    this.peelT = exploded;
    this.crossDepthT = crossDepth;
    const count = this.layers.length;
    const peeledCount = Math.min(count, Math.max(0, crossDepth));
    this.layers.forEach((layer, i) => {
      const gap = 0.55;
      const explodeLift = exploded * gap * i;
      const isPeeled = i >= count - peeledCount;
      const sectionLift = isPeeled ? (i - (count - peeledCount) + 1) * 0.42 : 0;
      const targetOpacity = isPeeled ? 0.12 : 1;
      layer.group.position.y = layer.baseY + explodeLift + sectionLift;
      for (const mat of layer.materials) {
        mat.transparent = true;
        mat.opacity = instant ? targetOpacity : mat.opacity + (targetOpacity - mat.opacity) * 0.3;
      }
    });
  }

  update(dt: number): void {
    if (!this.editController && typeof window !== 'undefined') {
      const lab = (window as unknown as { __lab?: { worldRef?: { current?: unknown } } }).__lab;
      if (lab?.worldRef?.current) {
        this.editController = attachDirectEditing(this);
      }
    }
    const eps = 0.001;
    if (Math.abs(this.peelT - this.peelGoal) > eps || Math.abs(this.crossDepthT - this.crossDepthGoal) > eps) {
      const k = 1 - Math.exp(-6 * dt);
      this.peelT += (this.peelGoal - this.peelT) * k;
      this.crossDepthT += (this.crossDepthGoal - this.crossDepthT) * k;
      this.applyPeel(this.peelT, Math.round(this.crossDepthT));
    }
    this.polyCellViewer.update(dt);

    // Animate spring-loaded probe contact engagement for both built-in & placed probes.
    for (const entry of this.builtinProbes) {
      if (!entry.state.contacted || entry.state.progress < 1) {
        stepProbeContact(entry.state, dt);
        this.applyProbeSpringVisual(entry);
      }
    }
    for (const entry of this.probePinMeshes.values()) {
      if (!entry.state.contacted || entry.state.progress < 1) {
        stepProbeContact(entry.state, dt);
        this.applyProbeSpringVisual(entry);
      }
    }

    const time = performance.now() * 0.001;
    this.primitiveCells.forEach(({ cell }, i) => {
      const body = cell.children[0] as THREE.Mesh;
      const mat = body.material as THREE.MeshStandardMaterial;
      mat.emissiveIntensity = 0.42 + 0.12 * Math.sin(time * 1.4 + i);
    });
  }

  layerY(key: LayerKey): number {
    return this.layers.find((l) => l.key === key)?.baseY ?? this.stackTopY;
  }

  /**
   * Sync user-placed 3D spring-loaded probes with store probes.
   * Each probe animates down onto its target component contact plane and compresses
   * its spring plunger once seated; visibility respects active Silicon view mode.
   */
  syncProbePins(pins: Array<{ id: number; color: string; x: number; z: number; targetId?: string }>): void {
    const wanted = new Set(pins.map((p) => p.id));
    for (const [id, entry] of [...this.probePinMeshes]) {
      if (!wanted.has(id)) {
        this.hiddenWaferChildren.delete(entry.mesh);
        entry.mesh.dispose();
        this.probePinMeshes.delete(id);
      }
    }
    const storeProbes = labBridge()?.store?.get()?.probes ?? [];
    for (const p of pins) {
      const worldX = -2 + p.x * 1.4;
      const contactY = this.layerY('met3') + 0.48;
      const worldZ = -1.4 + p.z * 1.2;
      const targetId = p.targetId ?? storeProbes.find((sp) => sp.id === p.id)?.targetId ?? null;
      const existing = this.probePinMeshes.get(p.id);
      if (existing) {
        existing.contactTipLocal.set(worldX, contactY, worldZ);
        retargetProbeContact(existing.state, worldX, contactY, worldZ, targetId);
        this.applyProbeSpringVisual(existing);
        continue;
      }
      const colorHex = new THREE.Color(p.color).getHex();
      const pin = createSpringProbeNeedle(0.9, colorHex, probeMaterials);
      pin.name = `probe-pin-${p.id}`;
      const plunger = pin.getObjectByName('spring plunger');
      const tip = pin.getObjectByName('gold pogo tip');
      const state = createProbeContactState(p.id, targetId, worldX, contactY, worldZ, { immediate: false });
      const userTipLen = describeSpringProbe(0.9).tip;
      const entry: AnimatedProbeEntry = {
        mesh: pin,
        state,
        plungerBaseY: plunger ? plunger.position.y : 0.45,
        tipBaseY: tip ? tip.position.y : 0.9 + userTipLen / 2,
        baseDir: new THREE.Vector3(0, -1, 0),
        contactTipLocal: new THREE.Vector3(worldX, contactY, worldZ),
        tipTotalLen: 0.9 + userTipLen,
      };
      this.applyProbeSpringVisual(entry);
      if (this.viewMode !== 'wafer') {
        pin.visible = false;
        this.hiddenWaferChildren.set(pin, true);
      }
      this.group.add(pin);
      this.probePinMeshes.set(p.id, entry);
    }
  }
}
