import * as THREE from 'three';
import { MAT } from './materials.js';
import { createBeveledSlab } from './cadGeometry.js';
import { REFERENCE } from '../data/reference.js';
import { createLiveRunner, packetRouteFor } from './soc/liveExec.js';
type SocLiveRunner = ReturnType<typeof createLiveRunner>;
type SocLiveEvent = Record<string, any>;
import type { CellOperatingPoint, TileTelemetry } from './soc/tileDrilldown.js';
import {
  DEFAULT_PACKAGE_VIEW_MODE,
  beginPackageTransition,
  createCutawayIhsLid,
  createPackageBoardAssembly,
  createPackageTransitionState,
  derivePackageSpec,
  snapshotPackageViewState,
  stepPackageTransition,
} from './soc/packageGeometry.js';
import * as chipEngine from '@chip/index.mjs';

export type PackageViewMode = 'closed' | 'cutaway' | 'exploded';

export interface PackageViewState {
  mode: PackageViewMode;
  lidY: number;
  targetLidY: number;
  explodeFactor: number;
  transitionComplete: boolean;
  dieVisible: boolean;
  tolerance: number;
}

/**
 * WP-4.7 — a tile picked by direct 3D raycast in the SoC Architect view.
 * `chipletId` carries the solver tile zone (cpu/tpu/gpu/mem/npu) whose live
 * telemetry feeds the Layer-1 stress drill-down.
 */
export interface TileSelection {
  /** `'cpu' | 'tpu' | 'gpu' | 'mem' | 'npu' | 'tpu-tile-<r>-<c>'`. */
  tileId: string;
  /** Human label shown in the inspector stress panel. */
  label: string;
  kind: 'chiplet' | 'tpu-tile';
  /** The die zone supplying solver telemetry (temp/power). */
  chipletId: string;
  /** Instance index 0..63 for TPU MAC tiles. */
  instanceIndex?: number;
}

export interface SocTile {
  id: string;
  name: string;
  group: THREE.Group;
  /** Thermal/emissive plane whose glow maps real tile temperature. */
  thermalPlane: THREE.Mesh;
  thermalMat: THREE.MeshStandardMaterial;
  /** Idle power (W) computed from the 05 reference analytical model. */
  idlePowerW: number;
  /** Current power draw (W) — set by the live power model. */
  powerW: number;
  tempC: number;
}

/**
 * Bay 3 — Full-Chip & Unified-Memory SoC Bay (WP-7.3).
 * Dimensioned from sealed data/cad-specs/02_pcb_bga_soc_packages.json and
 * 05/07 reference baselines:
 *   - Default cutaway brushed-aluminum IHS (closed / cutaway / exploded modes)
 *   - ENIG FR-4 substrate with 8x5 BGA solder balls and 12 SMD 0402 capacitors
 *   - Silicon interposer + beveled CPU cluster (8 cores), 64-tile TPU array,
 *     96-EU GPU compute blocks, dual HBM/LPDDR5 memory stacks, optional NPU
 *   - Live instruction-driven interposer packets (WP-4.5) and raycast drill-down (WP-4.7)
 */
export class Bay3Soc {
  readonly group = new THREE.Group();
  readonly packageSpec = derivePackageSpec();
  tiles: SocTile[] = [];
  npuTile?: SocTile;
  flowCurves: Array<{ id: string; curve: THREE.Curve<THREE.Vector3> }> = [];
  private viewTransition = createPackageTransitionState(DEFAULT_PACKAGE_VIEW_MODE);
  private viewListeners = new Set<(state: PackageViewState) => void>();
  private chipletGroups: THREE.Group[] = [];
  private chipletBases = new Map<THREE.Group, [number, number]>();
  private busMeshes: THREE.Mesh[] = [];
  private tpuTiles?: THREE.InstancedMesh;
  private tpuTileMat?: THREE.MeshStandardMaterial;
  private tpuTileActivity: number[] = [];
  private gpuEuArray?: THREE.InstancedMesh;
  private cpuCoreArray?: THREE.InstancedMesh;
  private packageLid?: THREE.Group;
  private __liveRunnerIdentity = false;

  constructor() {
    this.buildBoard();
    this.buildChiplets();
    this.buildBusFabric();
    this.buildLabels();
    this.syncLidVisual();
  }

  private ownedTextures: THREE.Texture[] = [];
  private ownedMaterials: THREE.Material[] = [];

  private makeMicroDieTexture(
    label: string,
    sublabel: string,
    baseHex: string,
    accentHex: string,
    cols: number,
    rows: number
  ): THREE.CanvasTexture | null {
    if (typeof document === 'undefined') return null;
    const canvas = document.createElement('canvas');
    canvas.width = 512;
    canvas.height = 512;
    const ctx = canvas.getContext('2d');
    if (!ctx) return null;

    ctx.fillStyle = baseHex;
    ctx.fillRect(0, 0, 512, 512);

    // Subtle etched SRAM / macro cell bank grid
    const pad = 28;
    const inner = 512 - pad * 2;
    const cw = inner / cols;
    const ch = inner / rows;
    ctx.strokeStyle = 'rgba(203, 213, 225, 0.18)';
    ctx.lineWidth = 2;
    for (let r = 0; r < rows; r++) {
      for (let c = 0; c < cols; c++) {
        ctx.fillStyle = (r + c) % 2 === 0 ? 'rgba(255,255,255,0.04)' : 'rgba(0,0,0,0.08)';
        ctx.fillRect(pad + c * cw + 3, pad + r * ch + 3, cw - 6, ch - 6);
        ctx.strokeRect(pad + c * cw + 3, pad + r * ch + 3, cw - 6, ch - 6);
        // Fine internal metal routing tracks
        ctx.fillStyle = 'rgba(148, 163, 184, 0.12)';
        ctx.fillRect(pad + c * cw + 8, pad + r * ch + ch * 0.32, cw - 16, 2);
        ctx.fillRect(pad + c * cw + 8, pad + r * ch + ch * 0.68, cw - 16, 2);
      }
    }

    // Perimeter seal ring
    ctx.strokeStyle = accentHex;
    ctx.globalAlpha = 0.65;
    ctx.lineWidth = 5;
    ctx.strokeRect(12, 12, 488, 488);
    ctx.globalAlpha = 1;

    // Laser-etched dark backdrop plate + crisp silicon silkscreen label
    ctx.fillStyle = 'rgba(11, 13, 17, 0.72)';
    ctx.fillRect(96, 200, 320, 112);
    ctx.strokeStyle = 'rgba(255, 255, 255, 0.16)';
    ctx.lineWidth = 2;
    ctx.strokeRect(96, 200, 320, 112);

    ctx.fillStyle = '#eceff4';
    ctx.font = 'bold 54px monospace';
    ctx.textAlign = 'center';
    ctx.textBaseline = 'middle';
    ctx.fillText(label, 256, 244);

    ctx.fillStyle = accentHex;
    ctx.font = '600 22px monospace';
    ctx.fillText(sublabel, 256, 286);

    const tex = new THREE.CanvasTexture(canvas);
    tex.colorSpace = THREE.SRGBColorSpace;
    tex.anisotropy = 8;
    tex.needsUpdate = true;
    this.ownedTextures.push(tex);
    return tex;
  }

  private makeInterposerTexture(): THREE.CanvasTexture | null {
    if (typeof document === 'undefined') return null;
    const canvas = document.createElement('canvas');
    canvas.width = 512;
    canvas.height = 512;
    const ctx = canvas.getContext('2d');
    if (!ctx) return null;

    ctx.fillStyle = '#1f252f';
    ctx.fillRect(0, 0, 512, 512);

    // Fine silicon-interposer redistribution layer (RDL) orthogonal routing mesh
    ctx.strokeStyle = 'rgba(148, 163, 184, 0.10)';
    ctx.lineWidth = 1;
    for (let i = 0; i <= 512; i += 16) {
      ctx.beginPath();
      ctx.moveTo(i, 0);
      ctx.lineTo(i, 512);
      ctx.stroke();
      ctx.beginPath();
      ctx.moveTo(0, i);
      ctx.lineTo(512, i);
      ctx.stroke();
    }
    ctx.strokeStyle = 'rgba(196, 115, 59, 0.24)';
    ctx.lineWidth = 2;
    for (let i = 32; i < 512; i += 64) {
      ctx.beginPath();
      ctx.moveTo(i, 0);
      ctx.lineTo(i, 512);
      ctx.stroke();
      ctx.beginPath();
      ctx.moveTo(0, i);
      ctx.lineTo(512, i);
      ctx.stroke();
    }
    // Micro-bump pad dot matrix hints
    ctx.fillStyle = 'rgba(216, 176, 72, 0.25)';
    for (let x = 24; x < 512; x += 32) {
      for (let y = 24; y < 512; y += 32) {
        ctx.fillRect(x - 1, y - 1, 2, 2);
      }
    }

    const tex = new THREE.CanvasTexture(canvas);
    tex.colorSpace = THREE.SRGBColorSpace;
    tex.anisotropy = 8;
    tex.wrapS = tex.wrapT = THREE.RepeatWrapping;
    tex.repeat.set(2, 1.5);
    tex.needsUpdate = true;
    this.ownedTextures.push(tex);
    return tex;
  }

  private buildBoard(): void {
    const board = createPackageBoardAssembly(this.packageSpec, {
      pcbGreen: MAT.pcbGreen,
      interposerGrey: MAT.interposerGrey,
      enigGold: MAT.enigGold,
    });
    const interposer = board.getObjectByName('silicon-interposer') as THREE.Mesh | undefined;
    const ipTex = this.makeInterposerTexture();
    if (interposer && ipTex) {
      const ipMat = new THREE.MeshPhysicalMaterial({
        color: 0xffffff,
        map: ipTex,
        metalness: 0.62,
        roughness: 0.28,
        clearcoat: 0.45,
        clearcoatRoughness: 0.22,
      });
      this.ownedMaterials.push(ipMat);
      interposer.material = ipMat;
    }
    this.group.add(board);
  }

  dispose(): void {
    for (const m of this.ownedMaterials.splice(0)) m.dispose();
    for (const t of this.ownedTextures.splice(0)) t.dispose();
  }

  private makeChiplet(
    id: string,
    name: string,
    size: [number, number],
    pos: [number, number, number],
    color: number,
    tileRows: number,
    tileCols: number,
    idlePowerW: number,
    opts?: {
      gridName?: string;
      beveledDie?: boolean;
      skipGrid?: boolean;
      dieLabel?: string;
      dieSublabel?: string;
      dieAccent?: string;
    }
  ): SocTile {
    const g = new THREE.Group();
    const substrate = new THREE.Mesh(
      createBeveledSlab(size[0], 0.14, size[1], 0.025),
      new THREE.MeshStandardMaterial({ color: 0x1b202b, metalness: 0.5, roughness: 0.48 })
    );
    substrate.position.y = 0.07;
    substrate.castShadow = true;
    substrate.receiveShadow = true;
    substrate.name = `${id}-substrate`;
    g.add(substrate);

    const dieW = Math.max(0.2, size[0] - 0.24);
    const dieD = Math.max(0.2, size[1] - 0.24);
    const dieGeom = opts?.beveledDie
      ? createBeveledSlab(dieW, 0.11, dieD, 0.022)
      : new THREE.BoxGeometry(dieW, 0.1, dieD);
    const baseHex = `#${color.toString(16).padStart(6, '0')}`;
    const dieTex = opts?.dieLabel
      ? this.makeMicroDieTexture(
          opts.dieLabel,
          opts.dieSublabel ?? '',
          baseHex,
          opts.dieAccent ?? '#38bdf8',
          Math.min(8, Math.max(2, tileCols)),
          Math.min(8, Math.max(2, tileRows))
        )
      : null;
    const dieMat = new THREE.MeshPhysicalMaterial({
      color: dieTex ? 0xffffff : color,
      map: dieTex,
      metalness: 0.62,
      roughness: 0.28,
      clearcoat: 0.55,
      clearcoatRoughness: 0.18,
    });
    this.ownedMaterials.push(dieMat);
    const die = new THREE.Mesh(dieGeom, dieMat);
    die.position.y = 0.19;
    die.castShadow = false;
    die.receiveShadow = true;
    die.name = `${id}-die`;
    g.add(die);

    // Crisp laser-etched front-apron nameplate so chiplet IDs remain legible over 3D arrays
    if (opts?.dieLabel && typeof document !== 'undefined') {
      const nc = document.createElement('canvas');
      nc.width = 256;
      nc.height = 64;
      const nctx = nc.getContext('2d');
      if (nctx) {
        nctx.fillStyle = '#0e1218';
        nctx.fillRect(0, 0, 256, 64);
        nctx.strokeStyle = opts.dieAccent ?? '#38bdf8';
        nctx.lineWidth = 4;
        nctx.strokeRect(2, 2, 252, 60);
        nctx.fillStyle = '#eceff4';
        nctx.font = 'bold 34px monospace';
        nctx.textAlign = 'center';
        nctx.textBaseline = 'middle';
        nctx.fillText(opts.dieLabel, 128, 34);
        const nTex = new THREE.CanvasTexture(nc);
        nTex.colorSpace = THREE.SRGBColorSpace;
        nTex.anisotropy = 8;
        this.ownedTextures.push(nTex);
        const plateMat = new THREE.MeshBasicMaterial({ map: nTex });
        this.ownedMaterials.push(plateMat);
        const plateW = Math.min(size[0] * 0.62, 1.15);
        const plate = new THREE.Mesh(new THREE.PlaneGeometry(plateW, plateW * 0.24), plateMat);
        plate.position.set(0, 0.085, size[1] * 0.5 + 0.012);
        plate.name = `${id}-label-plate`;
        plate.raycast = () => {};
        g.add(plate);
      }
    }

    if (!opts?.skipGrid) {
      const margin = Math.min(0.22, size[0] * 0.1, size[1] * 0.1);
      const tileW = (size[0] - 2 * margin) / tileCols;
      const tileD = (size[1] - 2 * margin) / tileRows;
      const tileMat = new THREE.MeshStandardMaterial({
        color: 0x455064,
        emissive: 0x101a28,
        emissiveIntensity: 0.35,
        metalness: 0.55,
        roughness: 0.34,
      });
      const cellW = Math.max(0.05, tileW * 0.78);
      const cellD = Math.max(0.05, tileD * 0.78);
      const useBeveledCells = Boolean(opts?.beveledDie) && tileRows * tileCols <= 16;
      const cellGeom = useBeveledCells
        ? createBeveledSlab(cellW, 0.055, cellD, Math.min(0.01, cellW * 0.18, cellD * 0.18))
        : new THREE.BoxGeometry(cellW, 0.048, cellD);
      const grid = new THREE.InstancedMesh(cellGeom, tileMat, tileRows * tileCols);
      grid.name = opts?.gridName ?? `${id}-tile-array`;
      grid.castShadow = false;
      const dummy = new THREE.Object3D();
      let t = 0;
      for (let r = 0; r < tileRows; r++) {
        for (let c = 0; c < tileCols; c++) {
          dummy.position.set(
            -size[0] / 2 + margin + tileW * (c + 0.5),
            0.265,
            -size[1] / 2 + margin + tileD * (r + 0.5)
          );
          dummy.updateMatrix();
          grid.setMatrixAt(t++, dummy.matrix);
        }
      }
      grid.instanceMatrix.needsUpdate = true;
      g.add(grid);
      if (id === 'gpu') this.gpuEuArray = grid;
      if (id === 'cpu') this.cpuCoreArray = grid;
    }

    // Translucent thermal overlay plane — maps live Fourier solver heat without
    // hiding the beveled cores, 96 GPU EUs, 64 TPU MACs or HBM stacks underneath.
    const thermalMat = new THREE.MeshStandardMaterial({
      color: 0x1a2230,
      emissive: 0x223648,
      emissiveIntensity: 0.28,
      transparent: true,
      opacity: 0.36,
      depthWrite: false,
    });
    const thermalPlane = new THREE.Mesh(new THREE.PlaneGeometry(size[0] - 0.18, size[1] - 0.18), thermalMat);
    thermalPlane.rotation.x = -Math.PI / 2;
    thermalPlane.position.y = 0.305;
    thermalPlane.name = `${id}-thermal-overlay`;
    g.add(thermalPlane);

    g.position.set(pos[0], pos[1], pos[2]);
    g.name = `tile-${id}`;
    g.userData.dimensionsMm = { w: size[0], d: size[1] };
    // Capture the active render camera for direct 3D raycast picking.
    thermalMat.onBeforeRender = (renderer, _scene, camera) => {
      this.pickCamera = camera as THREE.PerspectiveCamera | THREE.OrthographicCamera;
      this.ensurePointerHook(renderer.domElement);
    };
    this.group.add(g);
    const tile: SocTile = { id, name, group: g, thermalPlane, thermalMat, idlePowerW, powerW: idlePowerW, tempC: 45 };
    this.tiles.push(tile);
    this.chipletGroups.push(g);
    this.chipletBases.set(g, [pos[0], pos[2]]);
    return tile;
  }

  private buildHbmStacks(memTile: SocTile): void {
    const stackMat = new THREE.MeshStandardMaterial({
      color: 0x3b3158,
      metalness: 0.58,
      roughness: 0.28,
    });
    const tierGapMat = new THREE.MeshStandardMaterial({
      color: 0xb5bcc4,
      metalness: 0.85,
      roughness: 0.25,
    });
    for (const st of this.packageSpec.blocks.mem.stacks) {
      const stackGroup = new THREE.Group();
      stackGroup.name = st.id;
      stackGroup.position.set(st.localX, 0.24, st.localZ);
      stackGroup.userData.dimensionsMm = { w: st.w, d: st.d };
      const tierCount = 4;
      for (let k = 0; k < tierCount; k++) {
        const tier = new THREE.Mesh(
          createBeveledSlab(st.w - 0.16, 0.048, st.d - 0.16, 0.012),
          stackMat
        );
        tier.position.y = 0.03 + k * 0.058;
        tier.castShadow = false;
        tier.receiveShadow = true;
        stackGroup.add(tier);
        if (k < tierCount - 1) {
          const microBump = new THREE.Mesh(
            new THREE.BoxGeometry(st.w - 0.24, 0.01, st.d - 0.24),
            tierGapMat
          );
          microBump.position.y = 0.059 + k * 0.058;
          stackGroup.add(microBump);
        }
      }
      memTile.group.add(stackGroup);
    }
    // Elevate memory thermal overlay slightly above the 4-tier HBM stacks
    memTile.thermalPlane.position.y = 0.49;
  }

  private buildChiplets(): void {
    const arch = REFERENCE.architecture.parameters;
    const cpuRef = arch.riscv_rv32im;
    const tpuRef = arch.systolic_array_tpu;
    const gpuRef = arch.simt_gpu;
    const { cpu, tpu, gpu, mem, npu } = this.packageSpec.blocks;
    const y = this.packageSpec.die.baseY;

    this.makeChiplet(
      'cpu',
      'CPU Cluster (RV32IM ×8)',
      [cpu.w, cpu.d],
      [cpu.cx, y, cpu.cz],
      0x2c3850,
      2,
      4,
      (cpuRef.power_mw_at_100mhz_130nm / 1000) * 8,
      { gridName: 'cpu-core-array', beveledDie: true, dieLabel: 'RV32', dieSublabel: '8-CORE CLUSTER', dieAccent: '#38bdf8' }
    );

    this.makeChiplet(
      'tpu',
      `Systolic TPU (${tpuRef.grid_size.educational}×${tpuRef.grid_size.educational} INT8)`,
      [tpu.w, tpu.d],
      [tpu.cx, y, tpu.cz],
      0x50382c,
      8,
      8,
      tpuRef.power_w.tpu_v1 * 0.08,
      { beveledDie: true, skipGrid: true, dieLabel: 'TPU', dieSublabel: '8×8 SYSTOLIC', dieAccent: '#f59e0b' }
    );

    // 96-EU SIMT GPU compute array (8 x 12 = 96 instanced EUs per 02/05 reference)
    this.makeChiplet(
      'gpu',
      `SIMT GPU (${gpuRef.sm_count.intel_iris_xe_155u} EU)`,
      [gpu.w, gpu.d],
      [gpu.cx, y, gpu.cz],
      0x2c5038,
      8,
      12,
      gpuRef.power_w.intel_iris_xe_155u_tdp * 0.35,
      { gridName: 'gpu-eu-array', beveledDie: true, dieLabel: 'SIMT', dieSublabel: '96-EU COMPUTE', dieAccent: '#34d399' }
    );

    const memTile = this.makeChiplet(
      'mem',
      'Unified Memory Fabric (LPDDR5/HBM ×2)',
      [mem.w, mem.d],
      [mem.cx, y, mem.cz],
      0x3a2c50,
      2,
      10,
      2.1,
      { beveledDie: true, skipGrid: true, dieLabel: 'SRAM', dieSublabel: 'HBM/LPDDR5 ×2', dieAccent: '#c084fc' }
    );
    this.buildHbmStacks(memTile);

    this.npuTile = this.makeChiplet(
      'npu',
      'Multi-Radix NPU (Q4/ternary/binary)',
      [npu.w, npu.d],
      [npu.cx, y, npu.cz],
      0x50442c,
      3,
      3,
      1.2,
      { gridName: 'npu-radix-array', beveledDie: true, dieLabel: 'NPU', dieSublabel: 'Q4 MULTI-RADIX', dieAccent: '#fbbf24' }
    );
    this.npuTile.group.visible = false;

    // Brushed-aluminum cutaway IHS (12.5 x 9.0 mm), starts lifted in 'cutaway' mode.
    this.packageLid = createCutawayIhsLid(this.packageSpec, MAT.aluHeatSpreader);
    this.group.add(this.packageLid);
  }

  /**
   * 8×8 = 64 individually addressable MAC tiles. Per-tile color and emissive
   * intensity are driven by live switching activity from packages/chip-engine.
   */
  private buildTpuTileMatrix(): void {
    const tpu = this.tiles.find((t) => t.id === 'tpu');
    if (!tpu) return;
    this.tpuTileMat = new THREE.MeshStandardMaterial({
      color: 0xffffff,
      emissive: 0x2a1808,
      emissiveIntensity: 0.0,
      metalness: 0.48,
      roughness: 0.32,
    });
    this.tpuTiles = new THREE.InstancedMesh(new THREE.BoxGeometry(0.21, 0.065, 0.21), this.tpuTileMat, 64);
    this.tpuTiles.name = 'tpu-tile-matrix';
    this.tpuTiles.castShadow = false;
    this.tpuTileActivity = new Array(64).fill(0);
    const dummy = new THREE.Object3D();
    const baseColor = new THREE.Color(0x4a5464);
    let i = 0;
    for (let r = 0; r < 8; r++) {
      for (let c = 0; c < 8; c++) {
        dummy.position.set(-0.77 + c * 0.22, 0.34, -0.77 + r * 0.22);
        dummy.updateMatrix();
        this.tpuTiles.setMatrixAt(i, dummy.matrix);
        this.tpuTiles.setColorAt(i, baseColor);
        i++;
      }
    }
    this.tpuTiles.instanceMatrix.needsUpdate = true;
    this.tpuTiles.instanceColor!.needsUpdate = true;
    tpu.group.add(this.tpuTiles);
  }

  /** Per-tile switching activity 0..1 (64 entries) -> instance color + live emissive intensity. */
  setTpuTileActivity(activity: number[]): void {
    if (!this.tpuTiles) return;
    const color = new THREE.Color();
    let maxAct = 0;
    for (let i = 0; i < 64; i++) {
      const a = Math.max(0, Math.min(1, activity[i] ?? 0));
      this.tpuTileActivity[i] = a;
      if (a > maxAct) maxAct = a;
      // Cool grey -> amber -> crimson (switching intensity).
      color.setRGB(0.29 + a * 0.65, 0.33 + a * 0.18, 0.39 - a * 0.22);
      this.tpuTiles.setColorAt(i, color);
    }
    if (this.tpuTiles.instanceColor) this.tpuTiles.instanceColor.needsUpdate = true;
    if (this.tpuTileMat) {
      this.tpuTileMat.emissiveIntensity = maxAct > 0 ? 0.15 + maxAct * 0.85 : 0;
    }
  }

  private buildBusFabric(): void {
    this.buildTpuTileMatrix();
    const { cpu, tpu, gpu, mem } = this.packageSpec.blocks;
    const y = this.packageSpec.die.baseY + 0.08;
    // Interposer NoC routes aligned to spec-derived chiplet footprints:
    // 0: mem<->cpu, 1: mem<->tpu, 2: mem<->gpu, 3: cpu<->tpu, 4: tpu<->gpu
    const routes: Array<[THREE.Vector3, THREE.Vector3]> = [
      [new THREE.Vector3(mem.cx - 1.9, y, mem.cz - mem.d / 2), new THREE.Vector3(cpu.cx, y, cpu.cz + cpu.d / 2)],
      [new THREE.Vector3(tpu.cx, y, mem.cz - mem.d / 2), new THREE.Vector3(tpu.cx, y, tpu.cz + tpu.d / 2)],
      [new THREE.Vector3(mem.cx + 2.0, y, mem.cz - mem.d / 2), new THREE.Vector3(gpu.cx, y, gpu.cz + gpu.d / 2)],
      [new THREE.Vector3(cpu.cx + cpu.w / 2, y, cpu.cz), new THREE.Vector3(tpu.cx - tpu.w / 2, y, tpu.cz)],
      [new THREE.Vector3(tpu.cx + tpu.w / 2, y, tpu.cz), new THREE.Vector3(gpu.cx - gpu.w / 2, y, gpu.cz)],
    ];
    for (let i = 0; i < routes.length; i++) {
      const curve = new THREE.CatmullRomCurve3(routes[i]);
      this.flowCurves.push({ id: `bus-${i}`, curve });
      const tube = new THREE.Mesh(
        new THREE.TubeGeometry(curve, 20, 0.036, 8, false),
        new THREE.MeshStandardMaterial({
          color: 0xc4733b,
          emissive: 0x3b2c1a,
          emissiveIntensity: 0.22,
          metalness: 0.92,
          roughness: 0.24,
        })
      );
      tube.name = `bus-${i}`;
      this.busMeshes.push(tube);
      this.group.add(tube);

      // Multi-lane metallic silicon-interposer bus traces flanking the primary NoC route
      const startPt = routes[i][0];
      const endPt = routes[i][1];
      const dir = endPt.clone().sub(startPt).normalize();
      const perp = new THREE.Vector3(-dir.z, 0, dir.x);
      for (const laneOffset of [-0.14, -0.075, 0.075, 0.14]) {
        const offset = perp.clone().multiplyScalar(laneOffset);
        const laneCurve = new THREE.CatmullRomCurve3([
          startPt.clone().add(offset).setY(y - 0.012),
          endPt.clone().add(offset).setY(y - 0.012),
        ]);
        const laneMesh = new THREE.Mesh(
          new THREE.TubeGeometry(laneCurve, 12, 0.011, 6, false),
          Math.abs(laneOffset) > 0.1 ? MAT.enigGold : MAT.met2Copper
        );
        laneMesh.name = `interposer-lane-${i}`;
        laneMesh.raycast = () => {};
        this.group.add(laneMesh);
      }
    }

    // Curved catenary gold bond-wire arcs stitching the interposer edge down to PCB fingers
    const bondGroup = new THREE.Group();
    bondGroup.name = 'interposer-bond-wires';
    const ipW = this.packageSpec.interposer.w * 0.5;
    const ipD = this.packageSpec.interposer.d * 0.5;
    const topY = this.packageSpec.interposer.y + this.packageSpec.interposer.h * 0.5;
    const pcbTopY = this.packageSpec.pcb.y + this.packageSpec.pcb.h * 0.5;
    const addArc = (x0: number, z0: number, x1: number, z1: number) => {
      const midX = (x0 + x1) * 0.5;
      const midZ = (z0 + z1) * 0.5;
      const arc = new THREE.QuadraticBezierCurve3(
        new THREE.Vector3(x0, topY, z0),
        new THREE.Vector3(midX, topY + 0.16, midZ),
        new THREE.Vector3(x1, pcbTopY + 0.01, z1)
      );
      const wire = new THREE.Mesh(new THREE.TubeGeometry(arc, 10, 0.011, 5, false), MAT.goldPolished);
      wire.castShadow = false;
      wire.raycast = () => {};
      bondGroup.add(wire);
    };
    for (let k = -3; k <= 3; k++) {
      const x = k * 1.15;
      addArc(x, -ipD + 0.08, x, -ipD - 0.34);
      addArc(x, ipD - 0.08, x, ipD + 0.34);
    }
    for (let k = -2; k <= 2; k++) {
      const z = k * 1.15;
      addArc(-ipW + 0.08, z, -ipW - 0.34, z);
      addArc(ipW - 0.08, z, ipW + 0.34, z);
    }
    this.group.add(bondGroup);
  }

  private buildLabels(): void {}

  /** Optional multi-radix NPU swap. */
  setNpuAttached(attached: boolean): void {
    if (this.npuTile) this.npuTile.group.visible = attached;
    if (!attached && this.selected?.tileId === 'npu') this.clearSelection();
  }

  /** Discrete package view control: 'closed' | 'cutaway' | 'exploded'. */
  setPackageViewMode(mode: PackageViewMode): PackageViewState {
    beginPackageTransition(this.viewTransition, mode);
    this.syncLidVisual();
    const snap = this.getPackageViewState();
    for (const fn of this.viewListeners) fn(snap);
    return snap;
  }

  /** Current package view state (mode, lidY, targetLidY, transitionComplete, dieVisible). */
  getPackageViewState(): PackageViewState {
    return snapshotPackageViewState(this.viewTransition) as PackageViewState;
  }

  /** Subscribe to package view mode / completion changes. */
  onPackageViewChange(fn: (state: PackageViewState) => void): () => void {
    this.viewListeners.add(fn);
    return () => this.viewListeners.delete(fn);
  }

  /** Legacy boolean adapter: true -> 'exploded', false -> 'cutaway' (visible-die default). */
  setDisassembled(goal: number): void {
    this.setPackageViewMode(goal >= 0.5 ? 'exploded' : 'cutaway');
  }

  private syncLidVisual(): void {
    const lid = this.packageLid ?? this.group.getObjectByName('packageLid');
    if (lid) {
      lid.position.y = this.viewTransition.lidY;
      const cap = lid.getObjectByName('ihs-cutaway-cap');
      if (cap) {
        cap.visible = this.viewTransition.mode === 'closed';
      }
    }
    const explodeT = this.viewTransition.explodeFactor;
    const offsets: Array<[number, number]> = [
      [-1.1, -0.7],
      [0.15, -0.85],
      [1.15, -0.65],
      [0.0, 0.85],
      [1.0, 0.45],
    ];
    this.chipletGroups.forEach((g, i) => {
      const [ox, oz] = offsets[i % offsets.length];
      const [bx, bz] = this.chipletBases.get(g) ?? [0, 0];
      g.position.set(
        bx + ox * explodeT,
        this.packageSpec.die.baseY + explodeT * 0.48 * ((i % 2) + 1),
        bz + oz * explodeT
      );
    });
  }

  /**
   * Per-tile thermal zones — glow colour mapped from computed temperature:
   * 45 °C bluish idle -> 100 °C warm -> 200 °C Si thermal-runaway alarm.
   * (si_thermal_runaway_c = 200 in 06_failure_physics_thresholds.json)
   */
  setTileTemps(tempCs: Record<string, number>): void {
    for (const tile of this.tiles) {
      const t = tempCs[tile.id] ?? tile.tempC;
      tile.tempC = t;
      const mat = tile.thermalMat;
      if (t < 70) {
        mat.emissive.setHex(0x223648);
        mat.emissiveIntensity = 0.25;
      } else if (t < 100) {
        mat.emissive.setHex(0x8a5a20);
        mat.emissiveIntensity = 0.55;
      } else if (t < 200) {
        mat.emissive.setHex(0xb8641a);
        mat.emissiveIntensity = 0.9;
      } else {
        mat.emissive.setHex(0xc02418);
        mat.emissiveIntensity = 1.5;
      }
    }
  }

  /** Bus activity level per route 0..1 — drives emissive intensity from real traffic. */
  setBusActivity(levels: number[]): void {
    for (let i = 0; i < this.busMeshes.length; i++) {
      const mat = this.busMeshes[i].material as THREE.MeshStandardMaterial;
      const a = Math.max(0, Math.min(1, levels[i] ?? 0));
      mat.emissiveIntensity = 0.2 + a * 2.4;
    }
  }

  // ------------------------------------------------------------------
  // WP-4.5 — live-program packet flow
  // ------------------------------------------------------------------

  private livePackets?: THREE.InstancedMesh;
  private liveStates: Array<{ route: number; t: number; dir: 1 | -1; active: boolean }> = [];
  private liveQueue: Array<{ route: number; dir: 1 | -1 }> = [];
  private liveRunner: SocLiveRunner | null = null;
  private liveEmitted = 0;
  private liveHalted = true;
  private liveActivityLevels = [0, 0, 0, 0, 0];

  private buildLivePacketSystem(): void {
    if (this.livePackets) {
      this.livePackets.removeFromParent();
      this.livePackets.geometry.dispose();
      (this.livePackets.material as THREE.Material).dispose();
    }
    const LIVE_CAPACITY = 48;
    const mat = new THREE.MeshStandardMaterial({
      color: 0x8fd0ff,
      emissive: 0x3aa0ff,
      emissiveIntensity: 1.6,
      metalness: 0.3,
      roughness: 0.3,
    });
    this.livePackets = new THREE.InstancedMesh(new THREE.SphereGeometry(0.075, 8, 6), mat, LIVE_CAPACITY);
    this.livePackets.frustumCulled = false;
    this.livePackets.name = 'liveBusPackets';
    this.liveStates = Array.from({ length: LIVE_CAPACITY }, () => ({ route: 0, t: 0, dir: 1, active: false }));
    const hidden = new THREE.Object3D();
    hidden.position.set(0, -100, 0);
    hidden.updateMatrix();
    for (let i = 0; i < LIVE_CAPACITY; i++) this.livePackets.setMatrixAt(i, hidden.matrix);
    this.livePackets.instanceMatrix.needsUpdate = true;
    this.group.add(this.livePackets);
  }

  attachLiveRunner(runner: SocLiveRunner): void {
    this.buildLivePacketSystem();
    this.liveRunner = runner;
    this.liveHalted = true;
  }

  ensureLiveRunner(): SocLiveRunner {
    if (!this.liveRunner) {
      this.buildLivePacketSystem();
      this.liveRunner = createLiveRunner(chipEngine, {
        onPower: (watts: number) => {
          (globalThis as unknown as { __lab?: { physicsClient?: { setTilePower(w: number): void } } }).__lab?.physicsClient?.setTilePower(Math.min(180, watts));
        },
      });
      this.liveRunner.loadProgram('asm');
      this.liveHalted = false;
    }
    return this.liveRunner;
  }

  getLiveRunner(): SocLiveRunner | null {
    return this.liveRunner;
  }

  private enqueueLiveEvents(events: SocLiveEvent[]): void {
    for (const ev of events) {
      const route = packetRouteFor(ev);
      if (route === null) continue;
      if (this.liveQueue.length < 128) this.liveQueue.push(route as { route: number; dir: 1 | -1 });
      this.liveEmitted += 1;
    }
  }

  /** WP-8.3: clear stale interposer packets, bus glow, and tile activity before a new run. */
  resetRunTelemetry(): void {
    this.liveQueue = [];
    this.liveEmitted = 0;
    this.liveActivityLevels = [0, 0, 0, 0, 0];
    this.setBusActivity(this.liveActivityLevels);
    const hidden = new THREE.Object3D();
    hidden.position.set(0, -100, 0);
    hidden.updateMatrix();
    for (let i = 0; i < this.liveStates.length; i++) {
      this.liveStates[i].active = false;
      if (this.livePackets) this.livePackets.setMatrixAt(i, hidden.matrix);
    }
    if (this.livePackets) this.livePackets.instanceMatrix.needsUpdate = true;
    this.setTpuTileActivity(new Array(64).fill(0));
  }

  /** WP-8.3: inject admitted GPU or TPU packet events into the 3D interposer fabric. */
  injectLiveEvents(events: SocLiveEvent[]): void {
    this.buildLivePacketSystem();
    this.liveHalted = false;
    this.enqueueLiveEvents(events);
  }

  /** WP-8.3: modulate the 96-EU GPU array emissive indicator from admitted SIMT occupancy & divergence. */
  setGpuOccupancy(occupancy: number, divergentRatio: number): void {
    const occ = Math.max(0, Math.min(1, Number.isFinite(occupancy) ? occupancy : 0));
    const div = Math.max(0, Math.min(1, Number.isFinite(divergentRatio) ? divergentRatio : 0));
    const gpuTile = this.tiles.find((t) => t.id === 'gpu');
    if (gpuTile) {
      gpuTile.thermalMat.emissive.setRGB(0.15 + div * 0.75, 0.35 * occ + 0.1, 0.55 * (1 - div) + 0.15);
      gpuTile.thermalMat.emissiveIntensity = 0.25 + occ * 0.75;
    }
  }

  livePacketStats(): { active: number; queued: number; emitted: number; halted: boolean; running: boolean; levels: number[] } {
    return {
      active: this.liveStates.filter((p) => p.active).length,
      queued: this.liveQueue.length,
      emitted: this.liveEmitted,
      halted: this.liveHalted,
      running: this.liveRunner ? (this.liveRunner.state() as { running: boolean }).running : false,
      levels: [...this.liveActivityLevels],
    };
  }

  private updateLiveActivity(dt: number): void {
    const counts = [0, 0, 0, 0, 0];
    for (const p of this.liveStates) if (p.active) counts[p.route] += 1;
    counts.forEach((c, i) => {
      const target = Math.min(1, c / 6);
      this.liveActivityLevels[i] = Math.max(target, this.liveActivityLevels[i] - dt * 1.5);
    });
    this.setBusActivity(this.liveActivityLevels);
  }

  private updateLiveIdle(): void {
    if (this.liveActivityLevels.some((l) => l > 0.001)) {
      this.liveActivityLevels = this.liveActivityLevels.map(() => 0);
      this.setBusActivity(this.liveActivityLevels);
    }
  }

  // ------------------------------------------------------------------
  // WP-4.7 — direct 3D raycast tile selection + drill-down handoff
  // ------------------------------------------------------------------

  private pickCamera?: THREE.PerspectiveCamera | THREE.OrthographicCamera;
  private pickRaycaster = new THREE.Raycaster();
  private selectionMarker?: THREE.LineSegments;
  private selected: TileSelection | null = null;
  private pickCanvas?: HTMLCanvasElement;

  private ensurePointerHook(canvas: HTMLCanvasElement): void {
    if (this.pickCanvas === canvas) return;
    this.pickCanvas = canvas;
    let down: { id: number; x: number; y: number } | null = null;
    canvas.addEventListener('pointerdown', (event) => {
      if (this.group.visible && event.button === 0) down = { id: event.pointerId, x: event.clientX, y: event.clientY };
    }, { passive: true });
    canvas.addEventListener(
      'pointerup',
      (e: PointerEvent) => {
        const start = down;
        down = null;
        if (!this.group.visible || !this.pickCamera || start?.id !== e.pointerId || Math.hypot(e.clientX - start.x, e.clientY - start.y) > 5) return;
        // Closed opaque aluminum IHS covers the die — refuse picking occluded die tiles.
        if (!this.viewTransition.dieVisible) return;
        const rect = canvas.getBoundingClientRect();
        if (rect.width === 0 || rect.height === 0) return;
        const ndcX = ((e.clientX - rect.left) / rect.width) * 2 - 1;
        const ndcY = -(((e.clientY - rect.top) / rect.height) * 2 - 1);
        this.pickRaycaster.setFromCamera(new THREE.Vector2(ndcX, ndcY), this.pickCamera);
        const targets: THREE.Object3D[] = this.tiles.filter((tile) => tile.group.visible).map((tile) => tile.group);
        const hits = this.pickRaycaster.intersectObjects(targets, true);
        for (const hit of hits) {
          if (hit.object === this.tpuTiles && hit.instanceId !== undefined) {
            const index = hit.instanceId;
            const row = Math.floor(index / 8);
            const column = index % 8;
            this.setSelected({
              tileId: `tpu-tile-${row}-${column}`,
              label: `TPU MAC tile (r${row}, c${column})`,
              kind: 'tpu-tile',
              chipletId: 'tpu',
              instanceIndex: index,
            });
            return;
          }
          let p: THREE.Object3D | null = hit.object;
          while (p) {
            const n = p.name || '';
            if (n.startsWith('tile-')) {
              const id = n.slice(5);
              const tile = this.tiles.find((t) => t.id === id);
              if (tile) {
                this.setSelected({
                  tileId: id,
                  label: tile.name,
                  kind: 'chiplet',
                  chipletId: id,
                });
                return;
              }
            }
            p = p.parent;
          }
        }
      },
      { passive: true }
    );
  }

  private updateSelectionMarker(): void {
    if (!this.selected) return;
    if (!this.selectionMarker) {
      const box = new THREE.BoxGeometry(1, 1, 1);
      this.selectionMarker = new THREE.LineSegments(
        new THREE.EdgesGeometry(box),
        new THREE.LineBasicMaterial({ color: 0x2fd0ff, transparent: true, opacity: 0.95 })
      );
      box.dispose();
      this.selectionMarker.name = 'wp47-selection-marker';
      this.selectionMarker.frustumCulled = false;
      this.group.add(this.selectionMarker);
    }
    const anchor = this.selectionAnchorOf(this.selected);
    if (!anchor) return;
    this.selectionMarker.position.set(anchor.x, anchor.y, anchor.z);
    this.selectionMarker.scale.set(anchor.w, anchor.h, anchor.d);
    this.selectionMarker.visible = true;
  }

  private selectionAnchorOf(sel: TileSelection): { x: number; y: number; z: number; w: number; h: number; d: number } | null {
    if (sel.kind === 'tpu-tile') {
      if (!this.tpuTiles || sel.instanceIndex === undefined) return null;
      const matrix = new THREE.Matrix4();
      this.tpuTiles.getMatrixAt(sel.instanceIndex, matrix);
      const center = this.group.worldToLocal(this.tpuTiles.localToWorld(new THREE.Vector3().setFromMatrixPosition(matrix)));
      return { x: center.x, y: center.y, z: center.z, w: 0.25, h: 0.1, d: 0.25 };
    }
    const tile = this.tiles.find((t) => t.id === sel.tileId);
    if (!tile) return null;
    const box = new THREE.Box3().setFromObject(tile.group);
    const size = box.getSize(new THREE.Vector3());
    const center = box.getCenter(new THREE.Vector3());
    return { x: center.x, y: center.y, z: center.z, w: size.x * 1.04, h: size.y * 1.08, d: size.z * 1.04 };
  }

  setSelected(sel: TileSelection): void {
    this.selected = sel;
    this.updateSelectionMarker();
  }

  getSelection(): TileSelection | null {
    return this.selected;
  }

  clearSelection(): void {
    this.selected = null;
    if (this.selectionMarker) this.selectionMarker.visible = false;
  }

  drilldownTelemetry(snapshot: { vdd: number; temps: unknown }, powerScale: number): TileTelemetry | null {
    if (!this.selected || !Number.isFinite(powerScale) || powerScale < 0) return null;
    const sel = this.selected;
    const tile = this.tiles.find((t) => t.id === sel.chipletId);
    const temperatures = (snapshot.temps as { tiles?: Record<string, number> } | undefined)?.tiles;
    const junctionTempC = temperatures?.[sel.chipletId];
    if (!tile || junctionTempC === undefined || !Number.isFinite(junctionTempC)) return null;
    return {
      tileId: sel.tileId,
      tileName: sel.label,
      powerW: tile.idlePowerW * powerScale,
      junctionTempC,
      vddV: snapshot.vdd,
      activity: sel.instanceIndex === undefined ? null : this.tpuTileActivity[sel.instanceIndex],
      idlePowerW: tile.idlePowerW,
    };
  }

  openRepresentativeCell(point: CellOperatingPoint, cell: THREE.Group, silicon: THREE.Group): void {
    silicon.getObjectByName('wp47-representative-cell')?.removeFromParent();
    const inspection = new THREE.Group();
    inspection.name = 'wp47-representative-cell';
    inspection.userData.operatingPoint = point;
    const preview = cell.clone(true);
    preview.position.set(0, 0, 0);
    const bounds = new THREE.Box3().setFromObject(preview);
    const span = bounds.getSize(new THREE.Vector3());
    const center = bounds.getCenter(new THREE.Vector3());
    const scale = 2.6 / Math.max(span.x, span.y, span.z);
    preview.scale.setScalar(scale);
    preview.position.set(-center.x * scale, -bounds.min.y * scale, -center.z * scale);
    const load = point.loadOhm === null ? 'open circuit' : `${(point.loadOhm / 1000).toFixed(1)} kΩ`;
    const inspectionName = `${point.cell} · ${point.vddV.toFixed(2)} V · ${point.junctionTempC.toFixed(1)} °C · ${load}`;
    preview.traverse((object) => { object.name = inspectionName; });
    inspection.add(preview);
    inspection.position.set(-2.5, 0, 2.4);
    silicon.add(inspection);
  }

  tileScreenAnchor(tileId: string): { x: number; y: number; visible: boolean } | null {
    if (typeof document === 'undefined' || !this.pickCamera) return null;
    const canvas = this.pickCanvas;
    if (!canvas) return null;
    let anchor: { x: number; y: number; z: number } | null = null;
    const m = /^tpu-tile-(\d+)-(\d+)$/.exec(tileId);
    if (m) {
      if (!this.tpuTiles) return null;
      const row = Number(m[1]);
      const column = Number(m[2]);
      if (row >= 8 || column >= 8) return null;
      const matrix = new THREE.Matrix4();
      this.tpuTiles.getMatrixAt(row * 8 + column, matrix);
      const top = new THREE.Vector3().setFromMatrixPosition(matrix);
      top.y += 0.032;
      anchor = this.tpuTiles.localToWorld(top);
    } else {
      const tile = this.tiles.find((t) => t.id === tileId);
      if (!tile) return null;
      const box = new THREE.Box3().setFromObject(tile.group);
      const center = box.getCenter(new THREE.Vector3());
      anchor = { x: center.x, y: box.max.y, z: center.z };
    }
    const rect = canvas.getBoundingClientRect();
    const v = new THREE.Vector3(anchor.x, anchor.y, anchor.z).project(this.pickCamera);
    return {
      x: rect.left + ((v.x + 1) / 2) * rect.width,
      y: rect.top + ((1 - v.y) / 2) * rect.height,
      visible: v.z < 1 && v.x > -1 && v.x < 1 && v.y > -1 && v.y < 1,
    };
  }

  /** Expose package structural counts for acceptance verification. */
  packageStructureCounts(): { gpuEus: number; tpuTiles: number; cpuCores: number; smdCaps: number; bgaBalls: number; hbmStacks: number } {
    const capBodies = this.group.getObjectByName('smd-0402-bodies') as THREE.InstancedMesh | undefined;
    const bga = this.group.getObjectByName('bga-ball-array')?.getObjectByName('solder balls') as THREE.InstancedMesh | undefined;
    const hbm0 = this.group.getObjectByName('hbm-stack-0');
    const hbm1 = this.group.getObjectByName('hbm-stack-1');
    return {
      gpuEus: this.gpuEuArray?.count ?? 0,
      tpuTiles: this.tpuTiles?.count ?? 0,
      cpuCores: this.cpuCoreArray?.count ?? 0,
      smdCaps: capBodies?.count ?? 0,
      bgaBalls: bga?.count ?? 0,
      hbmStacks: Number(Boolean(hbm0)) + Number(Boolean(hbm1)),
    };
  }

  update(dt: number): void {
    const wasComplete = this.viewTransition.transitionComplete;
    const prevExplode = this.viewTransition.explodeFactor;
    if (!wasComplete) {
      stepPackageTransition(this.viewTransition, dt);
      this.syncLidVisual();
      if (this.viewTransition.transitionComplete) {
        const snap = this.getPackageViewState();
        for (const fn of this.viewListeners) fn(snap);
      }
    }

    if (this.selected && Math.abs(prevExplode - this.viewTransition.explodeFactor) > 1e-4) {
      this.updateSelectionMarker();
    }

    if (this.liveRunner && this.livePackets) {
      this.__liveRunnerIdentity = this.liveRunner === this.liveRunner;
      const st = this.liveRunner.state() as { running: boolean; halted: boolean };
      this.liveHalted = st.halted;
      const events = this.liveRunner.tick(dt);
      if (events.length > 0) this.enqueueLiveEvents(events);
      this.updateLiveActivity(dt);
      if (!st.running && !st.halted) this.updateLiveIdle();

      let spawned = 0;
      while (this.liveQueue.length > 0 && spawned < 8) {
        const slot = this.liveStates.find((p) => !p.active);
        if (!slot) break;
        const { route, dir } = this.liveQueue.shift()!;
        slot.route = route;
        slot.t = dir === 1 ? 0 : 1;
        slot.dir = dir;
        slot.active = true;
        spawned += 1;
      }

      const dummy = new THREE.Object3D();
      const speed = 1.35;
      this.liveStates.forEach((p, i) => {
        if (!p.active) return;
        p.t += dt * speed * p.dir;
        if (p.t >= 1 || p.t <= 0) {
          p.active = false;
          dummy.position.set(0, -100, 0);
        } else {
          const curve = this.flowCurves[p.route]?.curve;
          if (curve) {
            const pos = curve.getPoint(Math.min(1, Math.max(0, p.t)));
            dummy.position.copy(pos);
          } else {
            dummy.position.set(0, -100, 0);
          }
        }
        dummy.updateMatrix();
        this.livePackets!.setMatrixAt(i, dummy.matrix);
      });
      this.livePackets.instanceMatrix.needsUpdate = true;
    } else {
      this.updateLiveIdle();
    }
  }
}
