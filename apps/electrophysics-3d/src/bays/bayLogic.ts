import * as THREE from 'three';
import { MAT } from './materials.js';

export type LogicRadixFamily = 'binary' | 'ternary-balanced' | 'ternary-unbalanced' | 'q4' | 'custom';

export interface LogicPinPreview {
  name: string;
  direction: 'input' | 'output' | 'power' | 'ground';
  radix: 'binary' | 'ternary' | 'quaternary' | 'custom' | 'analog';
  digit: number;
  voltageV: number;
}

export interface InstantiatedCustomIc3D {
  instanceId: string;
  icId: string;
  label: string;
  radixDomain: string;
  pinCount: number;
  widthUm: number;
  heightUm: number;
  position: [number, number];
}

const RADIX_COLORS: Record<string, number> = {
  binary: 0x3b82f6,
  ternary: 0x10b981,
  quaternary: 0xf59e0b,
  custom: 0xa855f7,
  analog: 0xd4af37,
};

/**
 * Bay 6 — Logic & Custom ICs 3D workbench rig (WP-8.2):
 *  - FR-4 / ENIG test socket carrier board
 *  - Active multi-radix IC package with color-coded radix pin array and live
 *    pin-level voltage bars
 *  - Re-instantiated Custom 3D ICs placed onto the socket carrier
 */
export class BayLogic {
  readonly group = new THREE.Group();
  private activePackageGroup = new THREE.Group();
  private instantiatedGroup = new THREE.Group();
  private pinMeshes = new Map<string, THREE.Mesh>();

  constructor() {
    this.group.name = 'bay-logic';
    this.buildCarrierBoard();
    this.activePackageGroup.name = 'logic-active-ic';
    this.instantiatedGroup.name = 'logic-instantiated-ics';
    this.group.add(this.activePackageGroup);
    this.group.add(this.instantiatedGroup);
    this.rebuildActivePackage('q4_gate', 'quaternary', [
      { name: 'A', direction: 'input', radix: 'quaternary', digit: 2, voltageV: 1.2 },
      { name: 'B', direction: 'input', radix: 'quaternary', digit: 1, voltageV: 0.6 },
      { name: 'Y', direction: 'output', radix: 'quaternary', digit: 1, voltageV: 0.6 },
    ]);
  }

  private buildCarrierBoard(): void {
    // FR-4 green test board
    const board = new THREE.Mesh(new THREE.BoxGeometry(5.6, 0.14, 3.8), MAT.pcbGreen);
    board.position.set(0, 0.88, 0);
    board.receiveShadow = true;
    board.castShadow = true;
    board.name = 'logic-carrier-pcb';
    this.group.add(board);

    // ENIG gold ground ring
    const ring = new THREE.Mesh(new THREE.BoxGeometry(5.2, 0.02, 3.4), MAT.enigGold);
    ring.position.set(0, 0.96, 0);
    ring.name = 'logic-enig-ring';
    this.group.add(ring);

    const inner = new THREE.Mesh(new THREE.BoxGeometry(4.95, 0.025, 3.15), MAT.pcbBlack);
    inner.position.set(0, 0.965, 0);
    inner.name = 'logic-socket-cavity';
    this.group.add(inner);

    // Brass standoffs
    // Corner ENIG mounting rings + drilled vias
    const mRingGeo = new THREE.CylinderGeometry(0.14, 0.14, 0.018, 16);
    const mHoleGeo = new THREE.CylinderGeometry(0.075, 0.075, 0.022, 12);
    const mHoleMat = new THREE.MeshStandardMaterial({ color: 0x0a0d12, roughness: 0.9 });
    for (const [dx, dz] of [[-2.5, -1.6], [2.5, -1.6], [-2.5, 1.6], [2.5, 1.6]]) {
      const mRing = new THREE.Mesh(mRingGeo, MAT.enigGold);
      mRing.position.set(dx, 0.96, dz);
      const mHole = new THREE.Mesh(mHoleGeo, mHoleMat);
      mHole.position.set(dx, 0.962, dz);
      this.group.add(mRing, mHole);
    }

    // Crisp carrier board silkscreen nameplate
    if (typeof document !== 'undefined') {
      const c = document.createElement('canvas');
      c.width = 512;
      c.height = 96;
      const ctx = c.getContext('2d');
      if (ctx) {
        ctx.fillStyle = '#11161f';
        ctx.fillRect(0, 0, c.width, c.height);
        ctx.strokeStyle = 'rgba(212,175,55,0.55)';
        ctx.lineWidth = 3;
        ctx.strokeRect(4, 4, c.width - 8, c.height - 8);
        ctx.fillStyle = '#e2e8f0';
        ctx.font = 'bold 24px monospace';
        ctx.fillText('MULTI-RADIX EVALUATION CARRIER', 20, 42);
        ctx.fillStyle = '#94a3b8';
        ctx.font = '18px monospace';
        ctx.fillText('4L FR-4 · ENIG · ELECTROPHYSICS LAB V7.0', 20, 74);
        const tex = new THREE.CanvasTexture(c);
        tex.anisotropy = 4;
        const plate = new THREE.Mesh(
          new THREE.PlaneGeometry(2.6, 0.46),
          new THREE.MeshStandardMaterial({ map: tex, roughness: 0.45, metalness: 0.1 }),
        );
        plate.rotation.x = -Math.PI / 2;
        plate.position.set(0.9, 0.981, -1.24);
        plate.name = 'logic-carrier-silkscreen';
        this.group.add(plate);
      }
    }

    for (const [dx, dz] of [[-2.5, -1.6], [2.5, -1.6], [-2.5, 1.6], [2.5, 1.6]]) {
      const leg = new THREE.Mesh(new THREE.CylinderGeometry(0.08, 0.09, 0.88, 12), MAT.matteSteel);
      leg.position.set(dx, 0.44, dz);
      this.group.add(leg);
    }
  }

  rebuildActivePackage(icId: string, radixDomain: string, pins: LogicPinPreview[]): void {
    while (this.activePackageGroup.children.length > 0) {
      const child = this.activePackageGroup.children.pop()!;
      child.traverse((o) => {
        const m = o as THREE.Mesh;
        if (m.geometry) m.geometry.dispose();
      });
    }
    this.pinMeshes.clear();

    const pkgW = Math.max(1.5, Math.min(2.6, 1.1 + pins.length * 0.18));
    const pkgD = 1.35;
    const pkgH = 0.24;

    // Epoxy DIP/QFP package body
    const body = new THREE.Mesh(new THREE.BoxGeometry(pkgW, pkgH, pkgD), MAT.epoxyDie);
    body.position.set(-0.9, 1.11, 0);
    body.castShadow = true;
    body.name = `logic-pkg-${icId}`;
    this.activePackageGroup.add(body);

    // Brushed aluminum heat-spreader lid with radix accent bar
    const lid = new THREE.Mesh(new THREE.BoxGeometry(pkgW * 0.78, 0.03, pkgD * 0.72), MAT.aluHeatSpreader);
    lid.position.set(-0.9, 1.245, 0);
    lid.name = 'logic-pkg-lid';
    this.activePackageGroup.add(lid);

    // Pin-1 recessed chamfer dimple
    const pin1Dot = new THREE.Mesh(
      new THREE.CylinderGeometry(0.07, 0.07, 0.02, 16),
      new THREE.MeshStandardMaterial({ color: 0x94a3b8, roughness: 0.35, metalness: 0.5 }),
    );
    pin1Dot.position.set(-0.9 - pkgW * 0.34, 1.262, -pkgD * 0.3);
    pin1Dot.name = 'logic-pkg-pin1';
    this.activePackageGroup.add(pin1Dot);

    // Crisp laser-etched IC package silkscreen texture
    if (typeof document !== 'undefined') {
      const c = document.createElement('canvas');
      c.width = 512;
      c.height = 256;
      const ctx = c.getContext('2d');
      if (ctx) {
        ctx.fillStyle = '#1e242d';
        ctx.fillRect(0, 0, c.width, c.height);
        ctx.strokeStyle = 'rgba(226,232,240,0.28)';
        ctx.lineWidth = 4;
        ctx.strokeRect(12, 12, c.width - 24, c.height - 24);
        ctx.fillStyle = '#e2e8f0';
        ctx.font = 'bold 40px monospace';
        ctx.fillText(icId.toUpperCase().slice(0, 14), 32, 92);
        ctx.fillStyle = '#94a3b8';
        ctx.font = '26px monospace';
        ctx.fillText(`RADIX: ${radixDomain.toUpperCase()}`, 32, 152);
        ctx.fillText(`PINS: ${pins.length} · EP-V7`, 32, 202);
        const tex = new THREE.CanvasTexture(c);
        tex.anisotropy = 4;
        const labelPlate = new THREE.Mesh(
          new THREE.PlaneGeometry(pkgW * 0.72, pkgD * 0.64),
          new THREE.MeshStandardMaterial({ map: tex, roughness: 0.4, metalness: 0.15 }),
        );
        labelPlate.rotation.x = -Math.PI / 2;
        labelPlate.position.set(-0.9, 1.264, 0);
        labelPlate.name = 'logic-pkg-silkscreen';
        this.activePackageGroup.add(labelPlate);
      }
    }

    // Dual-side tinned copper gull-wing IC leads
    const leadsPerSide = Math.max(4, Math.min(10, pins.length + 2));
    const leadStep = (pkgW * 0.8) / Math.max(1, leadsPerSide - 1);
    const leadMat = new THREE.MeshStandardMaterial({ color: 0xdbe4ee, metalness: 0.88, roughness: 0.22 });
    for (let i = 0; i < leadsPerSide; i++) {
      const lx = -0.9 - pkgW * 0.4 + i * leadStep;
      for (const side of [-1, 1]) {
        const zEdge = side * (pkgD * 0.5 + 0.08);
        const leg = new THREE.Mesh(new THREE.BoxGeometry(0.055, 0.04, 0.18), leadMat);
        leg.position.set(lx, 1.03, zEdge);
        const foot = new THREE.Mesh(new THREE.BoxGeometry(0.055, 0.11, 0.04), leadMat);
        foot.position.set(lx, 1.075, side * (pkgD * 0.5 + 0.01));
        this.activePackageGroup.add(leg, foot);
      }
    }

    const accentColor = RADIX_COLORS[radixDomain] ?? RADIX_COLORS.custom;
    const stripeMat = new THREE.MeshStandardMaterial({
      color: accentColor,
      emissive: accentColor,
      emissiveIntensity: 0.45,
      roughness: 0.3,
      metalness: 0.4,
    });
    const stripe = new THREE.Mesh(new THREE.BoxGeometry(pkgW * 0.72, 0.02, 0.12), stripeMat);
    stripe.position.set(-0.9, 1.265, -pkgD * 0.24);
    stripe.name = 'logic-radix-stripe';
    this.activePackageGroup.add(stripe);

    // Pins on north & south edges
    const count = Math.max(1, pins.length);
    for (let i = 0; i < count; i++) {
      const pin = pins[i];
      const south = i % 2 === 0;
      const col = Math.floor(i / 2);
      const cols = Math.ceil(count / 2);
      const x = -0.9 - pkgW * 0.36 + (cols > 1 ? (col / (cols - 1)) * (pkgW * 0.72) : pkgW * 0.36);
      const z = south ? pkgD * 0.56 : -pkgD * 0.56;

      const pinColor = RADIX_COLORS[pin.radix] ?? RADIX_COLORS.analog;
      const intensity = 0.2 + Math.min(1, Math.max(0, pin.voltageV / 1.8)) * 0.75;
      const mat = new THREE.MeshStandardMaterial({
        color: pinColor,
        emissive: pinColor,
        emissiveIntensity: intensity,
        metalness: 0.75,
        roughness: 0.25,
      });
      const lead = new THREE.Mesh(new THREE.BoxGeometry(0.11, 0.06, 0.28), mat);
      lead.position.set(x, 1.02, z);
      lead.name = `logic-pin-${pin.name}`;
      this.activePackageGroup.add(lead);
      this.pinMeshes.set(pin.name, lead);
    }
  }

  syncInstantiatedIcs(instances: InstantiatedCustomIc3D[]): void {
    while (this.instantiatedGroup.children.length > 0) {
      const child = this.instantiatedGroup.children.pop()!;
      child.traverse((o) => {
        const m = o as THREE.Mesh;
        if (m.geometry) m.geometry.dispose();
      });
    }

    instances.forEach((inst, idx) => {
      const col = idx % 2;
      const row = Math.floor(idx / 2);
      const x = 0.85 + col * 1.15;
      const z = -0.85 + row * 0.85;
      const w = Math.max(0.62, Math.min(0.95, inst.widthUm / 25));
      const d = Math.max(0.48, Math.min(0.75, inst.heightUm / 25));

      const chip = new THREE.Mesh(new THREE.BoxGeometry(w, 0.18, d), MAT.epoxyDie);
      chip.position.set(x, 1.08, z);
      chip.castShadow = true;
      chip.name = `custom-ic-instance-${inst.instanceId}`;
      this.instantiatedGroup.add(chip);

      const accent = RADIX_COLORS[inst.radixDomain] ?? RADIX_COLORS.custom;
      const capMat = new THREE.MeshStandardMaterial({
        color: accent,
        emissive: accent,
        emissiveIntensity: 0.5,
        metalness: 0.6,
        roughness: 0.28,
      });
      const cap = new THREE.Mesh(new THREE.BoxGeometry(w * 0.74, 0.025, d * 0.68), capMat);
      cap.position.set(x, 1.18, z);
      cap.name = `custom-ic-cap-${inst.instanceId}`;
      this.instantiatedGroup.add(cap);

      // Gold gull-wing pins
      const pairs = Math.max(2, Math.min(4, Math.ceil(inst.pinCount / 2)));
      for (let p = 0; p < pairs; p++) {
        const px = x - w * 0.32 + (pairs > 1 ? (p / (pairs - 1)) * (w * 0.64) : w * 0.32);
        for (const side of [-1, 1]) {
          const leg = new THREE.Mesh(new THREE.BoxGeometry(0.07, 0.04, 0.14), MAT.enigGold);
          leg.position.set(px, 1.01, z + side * (d * 0.55));
          this.instantiatedGroup.add(leg);
        }
      }
    });
  }
}
