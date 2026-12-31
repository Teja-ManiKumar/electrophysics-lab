import * as THREE from 'three';
import { MAT } from './materials.js';
import { createBeveledSlab, createMachinedFlange, createSmdCapacitor0402 } from './cadGeometry.js';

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
  private disposableParts: Array<{ dispose(): void }> = [];
  private ownedCarrierTextures: THREE.Texture[] = [];
  private ownedCarrierMaterials: THREE.Material[] = [];

  private clearGroupDisposing(grp: THREE.Group): void {
    while (grp.children.length > 0) {
      const child = grp.children.pop()!;
      const maybeDisposable = child as unknown as { dispose?: () => void };
      if (typeof maybeDisposable.dispose === 'function') {
        maybeDisposable.dispose();
        continue;
      }
      child.traverse((o) => {
        const m = o as THREE.Mesh;
        if (m.isMesh) {
          if ((m as THREE.InstancedMesh).isInstancedMesh) (m as THREE.InstancedMesh).dispose();
          m.geometry?.dispose();
          const mat = m.material;
          if (mat && !(Object.values(MAT) as THREE.Material[]).includes(mat as THREE.Material)) {
            if (Array.isArray(mat)) {
              for (const entry of mat) {
                (entry as THREE.MeshStandardMaterial).map?.dispose();
                entry.dispose();
              }
            } else {
              (mat as THREE.MeshStandardMaterial).map?.dispose();
              mat.dispose();
            }
          }
        }
      });
    }
  }

  dispose(): void {
    this.clearGroupDisposing(this.activePackageGroup);
    this.clearGroupDisposing(this.instantiatedGroup);
    for (const d of this.disposableParts.splice(0)) d.dispose();
    for (const t of this.ownedCarrierTextures.splice(0)) t.dispose();
    for (const m of this.ownedCarrierMaterials.splice(0)) m.dispose();
  }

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
    // Beveled FR-4 green test carrier board
    const board = new THREE.Mesh(createBeveledSlab(5.6, 0.14, 3.8, 0.032), MAT.pcbGreen);
    board.position.set(0, 0.88, 0);
    board.receiveShadow = true;
    board.castShadow = true;
    board.name = 'logic-carrier-pcb';
    this.group.add(board);

    // Beveled ENIG gold ground ring & recessed socket cavity
    const ring = new THREE.Mesh(createBeveledSlab(5.2, 0.022, 3.4, 0.008), MAT.enigGold);
    ring.position.set(0, 0.956, 0);
    ring.name = 'logic-enig-ring';
    this.group.add(ring);

    const inner = new THREE.Mesh(createBeveledSlab(4.95, 0.026, 3.15, 0.008), MAT.pcbBlack);
    inner.position.set(0, 0.962, 0);
    inner.name = 'logic-socket-cavity';
    this.group.add(inner);

    // 4 gold-plated corner mounting rings (createMachinedFlange mini-vias)
    const mHoleGeo = new THREE.CylinderGeometry(0.075, 0.075, 0.04, 14);
    const mHoleMat = new THREE.MeshStandardMaterial({ color: 0x0a0d12, roughness: 0.9 });
    this.ownedCarrierMaterials.push(mHoleMat);
    for (const [dx, dz] of [[-2.5, -1.6], [2.5, -1.6], [-2.5, 1.6], [2.5, 1.6]]) {
      const mFlange = createMachinedFlange(0.18, 0.08, 0.03, 6);
      mFlange.position.set(dx, 0.962, dz);
      mFlange.name = 'logic-corner-mount';
      mFlange.traverse((o) => {
        const m = o as THREE.Mesh;
        if (!m.isMesh) return;
        m.material = m.name === 'socket-head fasteners' ? MAT.stainless : MAT.enigGold;
        m.castShadow = false;
      });
      this.disposableParts.push(mFlange);
      this.group.add(mFlange);

      const mHole = new THREE.Mesh(mHoleGeo, mHoleMat);
      mHole.position.set(dx, 0.962, dz);
      this.group.add(mHole);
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
        const plateMat = new THREE.MeshStandardMaterial({ map: tex, roughness: 0.45, metalness: 0.1 });
        this.ownedCarrierTextures.push(tex);
        this.ownedCarrierMaterials.push(plateMat);
        const plate = new THREE.Mesh(new THREE.PlaneGeometry(2.6, 0.46), plateMat);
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
    this.clearGroupDisposing(this.activePackageGroup);
    this.pinMeshes.clear();

    const pkgW = Math.max(1.5, Math.min(2.6, 1.1 + pins.length * 0.18));
    const pkgD = 1.35;
    const pkgH = 0.24;

    // Beveled dark-epoxy QFP package body
    const body = new THREE.Mesh(createBeveledSlab(pkgW, pkgH, pkgD, 0.036), MAT.epoxyDie);
    body.position.set(-0.9, 1.11, 0);
    body.castShadow = true;
    body.receiveShadow = true;
    body.name = `logic-pkg-${icId}`;
    this.activePackageGroup.add(body);

    // Beveled brushed aluminum heat-spreader lid
    const lid = new THREE.Mesh(createBeveledSlab(pkgW * 0.78, 0.036, pkgD * 0.72, 0.01), MAT.aluHeatSpreader);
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

    // Four-side instanced brushed-tin gull-wing IC leads (N/S + E/W)
    const leadsNS = Math.max(6, Math.min(12, pins.length + 4));
    const leadsEW = Math.max(4, Math.min(8, Math.ceil(leadsNS * 0.65)));
    const totalLeads = (leadsNS + leadsEW) * 2;
    const shoulderGeo = new THREE.BoxGeometry(0.05, 0.036, 0.17);
    const riserGeo = new THREE.BoxGeometry(0.05, 0.11, 0.036);
    const shoulders = new THREE.InstancedMesh(shoulderGeo, MAT.stainless, totalLeads);
    const risers = new THREE.InstancedMesh(riserGeo, MAT.stainless, totalLeads);
    shoulders.name = 'logic-qfp-leads';
    risers.name = 'logic-qfp-lead-risers';
    const ld = new THREE.Object3D();
    let li = 0;
    const stepNS = (pkgW * 0.82) / Math.max(1, leadsNS - 1);
    for (let i = 0; i < leadsNS; i++) {
      const lx = -0.9 - pkgW * 0.41 + i * stepNS;
      for (const side of [-1, 1]) {
        ld.position.set(lx, 1.015, side * (pkgD * 0.5 + 0.085));
        ld.rotation.set(0, 0, 0);
        ld.updateMatrix();
        shoulders.setMatrixAt(li, ld.matrix);
        ld.position.set(lx, 1.068, side * (pkgD * 0.5 + 0.015));
        ld.updateMatrix();
        risers.setMatrixAt(li, ld.matrix);
        li++;
      }
    }
    const stepEW = (pkgD * 0.78) / Math.max(1, leadsEW - 1);
    for (let i = 0; i < leadsEW; i++) {
      const lz = -pkgD * 0.39 + i * stepEW;
      for (const side of [-1, 1]) {
        ld.position.set(-0.9 + side * (pkgW * 0.5 + 0.085), 1.015, lz);
        ld.rotation.set(0, Math.PI / 2, 0);
        ld.updateMatrix();
        shoulders.setMatrixAt(li, ld.matrix);
        ld.position.set(-0.9 + side * (pkgW * 0.5 + 0.015), 1.068, lz);
        ld.updateMatrix();
        risers.setMatrixAt(li, ld.matrix);
        li++;
      }
    }
    shoulders.instanceMatrix.needsUpdate = true;
    risers.instanceMatrix.needsUpdate = true;
    this.activePackageGroup.add(shoulders, risers);

    // Flanking 0402 SMD decoupling capacitors seated beside the QFP socket
    for (const [cxOff, czOff, rotY] of [
      [-pkgW * 0.5 - 0.34, -0.34, Math.PI / 2],
      [-pkgW * 0.5 - 0.34, 0.34, Math.PI / 2],
      [pkgW * 0.5 + 0.34, -0.34, Math.PI / 2],
      [pkgW * 0.5 + 0.34, 0.34, Math.PI / 2],
    ]) {
      const cap = createSmdCapacitor0402();
      cap.scale.setScalar(0.24);
      cap.position.set(-0.9 + cxOff, 1.016, czOff);
      cap.rotation.y = rotY;
      cap.name = 'logic-decoupling-cap';
      this.activePackageGroup.add(cap);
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
    this.clearGroupDisposing(this.instantiatedGroup);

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
