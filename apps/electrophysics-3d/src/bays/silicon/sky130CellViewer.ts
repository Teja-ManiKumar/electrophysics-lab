import * as THREE from 'three';
import { createBeveledSlab } from '../cadGeometry.js';
import { buildAllCellLayouts } from './sky130Layout.mjs';
import type { Sky130Spec } from './sky130Spec.mjs';

interface LayoutPolygon {
  x: number;
  z: number;
  w: number;
  d: number;
  yBase: number;
  hScene: number;
  role: string;
  trace: string;
}
interface LayoutLayer {
  key: string;
  thicknessUm: number;
  thicknessScene: number;
  yBase: number;
  yTop: number;
  colorHex: number;
  clearcoat: boolean;
  polygons: LayoutPolygon[];
}
interface LayoutPin {
  name: string;
  index: number;
  x: number;
  z: number;
  layer: string;
}
interface CellLayout {
  cell: { name: string; gates: number; footprintWUm: number; footprintHUm: number };
  layers: LayoutLayer[];
  pins: LayoutPin[];
  counts: Record<string, number>;
  stackTopScene: number;
}

interface ViewerLayerRecord {
  key: string;
  groups: THREE.Group[];
  materials: THREE.MeshStandardMaterial[];
  baseOpacity: number;
  baseTransparent: boolean;
  baseY: number;
}

const METAL_LAYERS = new Set(['li1', 'met1', 'met2', 'met3']);
const DIELECTRIC_LAYERS = new Set(['nwell', 'psub', 'diffusion']);

export class Sky130PolyCellViewer {
  /** Dedicated Q4 Cell Stack root (1 scene unit = 1 um). */
  readonly group = new THREE.Group();
  /** Per-cell rigs keyed by verified cell name. */
  readonly cells = new Map<string, THREE.Group>();
  private layerRecords: ViewerLayerRecord[] = [];
  private layouts = new Map<string, CellLayout>();
  private peelT = 0;
  private peelGoal = 0;
  private crossDepthT = 0;
  private crossDepthGoal = 0;
  private sharedBox = new THREE.BoxGeometry(1, 1, 1);
  // Normalized unit beveled slab for crisp metal edges without footprint distortion.
  private sharedBeveledMetal = createBeveledSlab(1, 1, 1, 0.08);
  private interactive = false;
  readonly stageSpanUm: { width: number; stackTop: number };

  readonly presentation: {
    units: 'um';
    verticalExaggeration: number;
    substrateClipUm: number;
    substrateTrueThicknessUm: number;
    source: string;
  };

  constructor(spec: Sky130Spec) {
    this.group.name = 'sky130-poly-cell-stage';
    this.presentation = {
      units: 'um',
      verticalExaggeration: spec.verticalExaggeration,
      substrateClipUm: spec.substrateClipUm,
      substrateTrueThicknessUm: spec.substrateThicknessUm,
      source: 'data/cad-specs/01_sky130_primitives_geometry.json',
    };
    const gap = spec.gatePitchUm;
    const totalWidth = spec.cells.reduce((sum, c) => sum + c.footprintWUm, 0) + gap * (spec.cells.length - 1);
    this.stageSpanUm = { width: totalWidth, stackTop: 4.2 };
    this.group.userData = {
      wp: 'WP-7.4',
      ...this.presentation,
      layerOrder: spec.layers.map((l) => l.key),
      note: `1 scene unit = 1 µm; film stack vertically exaggerated ×${spec.verticalExaggeration} (declared in spec scene_note); substrate clipped at ${spec.substrateClipUm} µm (true wafer thickness ${spec.substrateThicknessUm} µm shown by the Wafer Bench)`,
    };
    this.build(spec);
  }

  private build(spec: Sky130Spec): void {
    this.layouts = buildAllCellLayouts(spec) as unknown as Map<string, CellLayout>;
    const materialsByKey = new Map<string, { mat: THREE.MeshStandardMaterial; baseOpacity: number; baseTransparent: boolean }>();

    for (const layer of spec.layers) {
      if (layer.clearcoat && layer.key === 'substrate') {
        const mat = new THREE.MeshPhysicalMaterial({
          color: layer.colorHex,
          metalness: 0.45,
          roughness: 0.28,
          clearcoat: 0.7,
          clearcoatRoughness: 0.16,
        });
        mat.userData.materialKind = 'clearcoat-substrate';
        materialsByKey.set(layer.key, { mat, baseOpacity: 1, baseTransparent: false });
      } else if (DIELECTRIC_LAYERS.has(layer.key)) {
        // Glossy translucent dielectric / well layers (single-pass clearcoat — zero multi-pass transmission cost).
        const baseOpacity = 0.72;
        const mat = new THREE.MeshPhysicalMaterial({
          color: layer.colorHex,
          metalness: 0.08,
          roughness: 0.18,
          clearcoat: 0.85,
          clearcoatRoughness: 0.12,
          transparent: true,
          opacity: baseOpacity,
          depthWrite: false,
        });
        mat.userData.materialKind = 'glossy-translucent-dielectric';
        materialsByKey.set(layer.key, { mat, baseOpacity, baseTransparent: true });
      } else if (METAL_LAYERS.has(layer.key)) {
        const mat = new THREE.MeshStandardMaterial({
          color: layer.colorHex,
          metalness: 0.92,
          roughness: 0.22,
        });
        mat.userData.materialKind = 'beveled-metal';
        materialsByKey.set(layer.key, { mat, baseOpacity: 1, baseTransparent: false });
      } else {
        const isVia = layer.key === 'mcon' || layer.key === 'via' || layer.key === 'via2';
        const mat = new THREE.MeshStandardMaterial({
          color: layer.colorHex,
          metalness: isVia ? 0.88 : 0.35,
          roughness: isVia ? 0.26 : 0.46,
        });
        mat.userData.materialKind = isVia ? 'via-plug' : 'poly-gate';
        materialsByKey.set(layer.key, { mat, baseOpacity: 1, baseTransparent: false });
      }
    }

    const gap = spec.gatePitchUm;
    const totalWidth = spec.cells.reduce((sum, c) => sum + c.footprintWUm, 0) + gap * (spec.cells.length - 1);
    let x = -totalWidth / 2;
    let maxTop = 0;
    const recordsByKey = new Map<string, ViewerLayerRecord>();

    for (const [cellName, layout] of this.layouts) {
      if (layout.stackTopScene > maxTop) maxTop = layout.stackTopScene;
      const rig = new THREE.Group();
      rig.name = `poly-cell-${cellName}`;
      rig.position.set(x + layout.cell.footprintWUm / 2, 0, 0);
      rig.userData = {
        cell: cellName,
        gates: layout.cell.gates,
        footprintUm: `${layout.cell.footprintWUm} × ${layout.cell.footprintHUm}`,
        pins: layout.pins.map((p) => ({ name: p.name, x: p.x, z: p.z, layer: p.layer })),
        layerSceneBands: layout.layers.map((l) => ({
          key: l.key,
          thicknessUm: l.thicknessUm,
          thicknessScene: l.thicknessScene,
          yBase: l.yBase,
          yTop: l.yTop,
        })),
        stackTopScene: layout.stackTopScene,
      };
      for (const layer of layout.layers) {
        const layerGroup = new THREE.Group();
        layerGroup.name = `poly-cell-${cellName}-layer-${layer.key}`;
        layerGroup.position.y = 0;
        const entry = materialsByKey.get(layer.key)!;
        this.addRoleMeshes(layerGroup, cellName, layer, entry.mat);
        rig.add(layerGroup);
        let record = recordsByKey.get(layer.key);
        if (!record) {
          record = {
            key: layer.key,
            groups: [],
            materials: [entry.mat],
            baseOpacity: entry.baseOpacity,
            baseTransparent: entry.baseTransparent,
            baseY: layer.yBase,
          };
          recordsByKey.set(layer.key, record);
        }
        record.groups.push(layerGroup);
      }
      this.group.add(rig);
      this.cells.set(cellName, rig);
      x += layout.cell.footprintWUm + gap;
    }
    this.stageSpanUm.stackTop = maxTop || 4.2;
    this.layerRecords = spec.layers.map((l) => recordsByKey.get(l.key)!);
  }

  private addRoleMeshes(layerGroup: THREE.Group, cellName: string, layer: LayoutLayer, mat: THREE.MeshStandardMaterial): void {
    const byRole = new Map<string, LayoutPolygon[]>();
    for (const poly of layer.polygons) {
      const list = byRole.get(poly.role) ?? [];
      list.push(poly);
      byRole.set(poly.role, list);
    }
    const useBeveled = METAL_LAYERS.has(layer.key);
    const geom = useBeveled ? this.sharedBeveledMetal : this.sharedBox;

    for (const [role, polys] of byRole) {
      const mesh = new THREE.InstancedMesh(geom, mat, polys.length);
      mesh.name = `${cellName}/${role}`;
      const dummy = new THREE.Object3D();
      polys.forEach((poly, i) => {
        dummy.position.set(poly.x, poly.yBase + poly.hScene / 2, poly.z);
        dummy.scale.set(poly.w, poly.hScene, poly.d);
        dummy.updateMatrix();
        mesh.setMatrixAt(i, dummy.matrix);
      });
      mesh.instanceMatrix.needsUpdate = true;
      mesh.computeBoundingBox();
      mesh.computeBoundingSphere();
      mesh.userData = {
        cell: cellName,
        layer: layer.key,
        role,
        trace: polys[0].trace,
        beveled: useBeveled,
      };
      // Guard raycasting: never yield picks when Q4 Cell Stack is inactive or hidden.
      const nativeRaycast = mesh.raycast.bind(mesh);
      mesh.raycast = (raycaster, intersects) => {
        if (!this.interactive || !this.group.visible || !this.group.parent) return;
        nativeRaycast(raycaster, intersects);
      };
      layerGroup.add(mesh);
    }
  }

  /** Enable or disable Q4 stage raycast interactivity (false in Wafer Bench mode). */
  setInteractive(enabled: boolean): void {
    this.interactive = enabled;
  }

  /** Sealed 12-layer audit (IDs, bounds, material kind, geometry type) for acceptance checks. */
  getLayerAudit(cellName = 'q4_inv'): Array<{
    key: string;
    id: string;
    polygonCount: number;
    yBase: number;
    yTop: number;
    thicknessUm: number;
    geometryTypes: string[];
    materialKind: string;
    transparent: boolean;
  }> {
    const layout = this.layouts.get(cellName);
    const rig = this.cells.get(cellName);
    if (!layout || !rig) return [];
    return layout.layers.map((layer) => {
      const id = `poly-cell-${cellName}-layer-${layer.key}`;
      const layerGroup = rig.getObjectByName(id);
      const geomTypes = new Set<string>();
      let materialKind = '';
      let transparent = false;
      let count = 0;
      layerGroup?.traverse((o) => {
        const m = o as THREE.InstancedMesh;
        if (!m.isInstancedMesh) return;
        count += m.count;
        geomTypes.add(m.geometry.type);
        const mat = m.material as THREE.MeshStandardMaterial;
        materialKind = String(mat.userData?.materialKind ?? '');
        transparent = Boolean(mat.transparent);
      });
      return {
        key: layer.key,
        id,
        polygonCount: count,
        yBase: layer.yBase,
        yTop: layer.yTop,
        thicknessUm: layer.thicknessUm,
        geometryTypes: [...geomTypes],
        materialKind,
        transparent,
      };
    });
  }

  setLayerVisibility(visible: Record<string, boolean>): void {
    for (const record of this.layerRecords) {
      const show = visible[record.key] ?? true;
      for (const g of record.groups) g.visible = show;
    }
  }

  setLayerOpacity(key: string, opacity: number): void {
    const record = this.layerRecords.find((r) => r.key === key);
    if (!record) return;
    for (const mat of record.materials) {
      mat.transparent = true;
      mat.opacity = Math.max(0.05, Math.min(1, opacity));
    }
  }

  setPeelTargets(exploded: number, crossDepth: number): void {
    this.peelGoal = exploded;
    this.crossDepthGoal = crossDepth;
  }

  private applyPeel(exploded: number, crossDepth: number, instant = false): void {
    this.peelT = exploded;
    this.crossDepthT = crossDepth;
    const count = this.layerRecords.length;
    const peeledCount = Math.min(count, Math.max(0, crossDepth));
    this.layerRecords.forEach((record, i) => {
      const gapLift = 0.55;
      const explodeLift = exploded * gapLift * i;
      const isPeeled = i >= count - peeledCount;
      const sectionLift = isPeeled ? (i - (count - peeledCount) + 1) * 0.42 : 0;
      const targetOpacity = isPeeled ? 0.12 : record.baseOpacity;
      for (const g of record.groups) g.position.y = explodeLift + sectionLift;
      for (const mat of record.materials) {
        mat.transparent = isPeeled || record.baseTransparent || targetOpacity < 0.999;
        mat.opacity = instant ? targetOpacity : mat.opacity + (targetOpacity - mat.opacity) * 0.3;
      }
    });
  }

  get isIdle(): boolean {
    return Math.abs(this.peelT - this.peelGoal) <= 0.001 && Math.abs(this.crossDepthT - this.crossDepthGoal) <= 0.001;
  }

  update(dt: number): void {
    const eps = 0.001;
    if (Math.abs(this.peelT - this.peelGoal) > eps || Math.abs(this.crossDepthT - this.crossDepthGoal) > eps) {
      const k = 1 - Math.exp(-6 * dt);
      this.peelT += (this.peelGoal - this.peelT) * k;
      this.crossDepthT += (this.crossDepthGoal - this.crossDepthT) * k;
      this.applyPeel(this.peelT, Math.round(this.crossDepthT));
    }
  }

  countPolygons(cellName: string, layerKey: string, role?: string): number {
    const rig = this.cells.get(cellName);
    if (!rig) return 0;
    const layerGroup = rig.getObjectByName(`poly-cell-${cellName}-layer-${layerKey}`);
    if (!layerGroup) return 0;
    let total = 0;
    layerGroup.traverse((o) => {
      const m = o as THREE.InstancedMesh;
      if (!m.isInstancedMesh) return;
      const u = m.userData as { layer?: string; role?: string };
      if (u.layer !== layerKey) return;
      if (role && u.role !== role) return;
      total += m.count;
    });
    return total;
  }

  pins(cellName: string): LayoutPin[] {
    return (this.layouts.get(cellName)?.pins ?? []) as LayoutPin[];
  }

  totalPolygons(): number {
    let total = 0;
    for (const cellName of this.cells.keys()) {
      const rig = this.cells.get(cellName)!;
      rig.traverse((o) => {
        const m = o as THREE.InstancedMesh;
        if (m.isInstancedMesh) total += m.count;
      });
    }
    return total;
  }

  dispose(): void {
    this.sharedBox.dispose();
    this.sharedBeveledMetal.dispose();
  }
}
