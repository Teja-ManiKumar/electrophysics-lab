import * as THREE from 'three';
import {
  buildBreadboardBase,
  buildComponentMesh,
  buildJumperOrTraceMesh,
  buildPcbBase,
  type BoardComponent3D,
  type BoardJumper3D,
} from './board/breadboardGeometry.js';
import { buildSensorModuleMesh, type ActiveSensorVisual } from './board/sensorGeometry.js';
import type { BoardPhysicsOverlay } from './board/physicsOverlay.mjs';

export interface Board3DSyncState {
  viewMode: 'breadboard' | 'schematic' | 'pcb';
  components: BoardComponent3D[];
  jumpers: BoardJumper3D[];
  litIds?: Record<string, boolean>;
}

/**
 * Bay 7 — Embedded & Board Lab 3D workbench rig (WP-10.1):
 * Renders either the parametric 30-column solderless 3D Breadboard or the
 * linked 2-layer FR-4 3D PCB view over the exact same canonical netlist.
 */
export class BayBoard {
  readonly group = new THREE.Group();
  private breadboardBase: THREE.Group;
  private pcbBase: THREE.Group;
  private dynamicGroup = new THREE.Group();
  private sensorGroup = new THREE.Group();
  private overlayGroup = new THREE.Group();
  private rotorMesh: THREE.Object3D | null = null;
  private rotorOmega = 0;
  private haloMeshes: THREE.Mesh[] = [];
  private overlayClock = 0;
  private lastSig = '';

  constructor() {
    this.group.name = 'bay-board';
    this.breadboardBase = buildBreadboardBase();
    this.pcbBase = buildPcbBase();
    this.pcbBase.visible = false;
    this.dynamicGroup.name = 'board-dynamic-parts';
    this.group.add(this.breadboardBase);
    this.group.add(this.pcbBase);
    this.sensorGroup.name = 'board-active-sensor';
    this.overlayGroup.name = 'board-physics-overlay';
    this.group.add(this.dynamicGroup);
    this.group.add(this.sensorGroup);
    this.group.add(this.overlayGroup);
  }

  sync(state: Board3DSyncState): void {
    const pcbMode = state.viewMode === 'pcb';
    this.breadboardBase.visible = !pcbMode;
    this.pcbBase.visible = pcbMode;

    const sig = JSON.stringify({
      pcbMode,
      components: state.components,
      jumpers: state.jumpers,
      litIds: state.litIds ?? {},
    });
    if (sig === this.lastSig) return;
    this.lastSig = sig;

    while (this.dynamicGroup.children.length > 0) {
      this.dynamicGroup.remove(this.dynamicGroup.children[0]);
    }

    for (const comp of state.components) {
      const lit = Boolean(state.litIds?.[comp.id]);
      this.dynamicGroup.add(buildComponentMesh(comp, pcbMode, lit));
    }
    for (const j of state.jumpers) {
      this.dynamicGroup.add(buildJumperOrTraceMesh(j, pcbMode));
    }
  }

  syncSensor(sensor: ActiveSensorVisual | null): void {
    while (this.sensorGroup.children.length > 0) {
      this.sensorGroup.remove(this.sensorGroup.children[0]);
    }
    if (sensor) {
      this.sensorGroup.add(buildSensorModuleMesh(sensor));
    }
  }

  /** Project live v6.0 PCB thermal/DRC or Mech rotor telemetry onto the 3D board. */
  syncPhysicsOverlay(overlay: BoardPhysicsOverlay | null): void {
    while (this.overlayGroup.children.length > 0) {
      this.overlayGroup.remove(this.overlayGroup.children[0]);
    }
    this.rotorMesh = null;
    this.rotorOmega = 0;
    this.haloMeshes = [];
    if (!overlay) return;

    for (const trace of overlay.heatTraces) {
      const dx = trace.x2 - trace.x1;
      const dz = trace.z2 - trace.z1;
      const len = Math.max(0.1, Math.hypot(dx, dz));
      const geo = new THREE.BoxGeometry(len, 0.045, 0.14);
      const mat = new THREE.MeshStandardMaterial({
        color: trace.colorHex,
        emissive: trace.colorHex,
        emissiveIntensity: trace.overTemp ? 1.4 : 0.65,
        roughness: 0.35,
        metalness: 0.25,
      });
      const mesh = new THREE.Mesh(geo, mat);
      mesh.position.set((trace.x1 + trace.x2) * 0.5, 0.38, (trace.z1 + trace.z2) * 0.5);
      mesh.rotation.y = -Math.atan2(dz, dx);
      mesh.name = `overlay-heat-${trace.id}`;
      this.overlayGroup.add(mesh);
    }

    for (const halo of overlay.drcHalos) {
      const geo = new THREE.RingGeometry(halo.radius * 0.65, halo.radius, 32);
      const mat = new THREE.MeshBasicMaterial({
        color: halo.colorHex,
        side: THREE.DoubleSide,
        transparent: true,
        opacity: 0.85,
      });
      const ring = new THREE.Mesh(geo, mat);
      ring.rotation.x = -Math.PI / 2;
      ring.position.set(halo.x, 0.42, halo.z);
      ring.name = `overlay-drc-${halo.id}`;
      this.overlayGroup.add(ring);
      this.haloMeshes.push(ring);
    }

    if (overlay.rotor) {
      const rotorGroup = new THREE.Group();
      rotorGroup.name = 'overlay-mech-rotor';
      rotorGroup.position.set(0, 0.65, 0);

      const hub = new THREE.Mesh(
        new THREE.CylinderGeometry(0.28, 0.28, 0.22, 24),
        new THREE.MeshStandardMaterial({
          color: overlay.rotor.colorHex,
          emissive: overlay.rotor.colorHex,
          emissiveIntensity: overlay.rotor.stalled ? 1.1 : 0.35,
          metalness: 0.7,
          roughness: 0.25,
        }),
      );
      const blade = new THREE.Mesh(
        new THREE.BoxGeometry(1.1, 0.06, 0.14),
        new THREE.MeshStandardMaterial({ color: 0xeceff4, metalness: 0.8, roughness: 0.2 }),
      );
      blade.position.y = 0.12;
      rotorGroup.add(hub, blade);
      this.overlayGroup.add(rotorGroup);
      this.rotorMesh = rotorGroup;
      this.rotorOmega = overlay.rotor.omegaRadS;
    }
  }

  /** Advance animated 3D rotor and pulsing DRC violation halos. */
  tick(dt: number): void {
    this.overlayClock += dt;
    if (this.rotorMesh && Math.abs(this.rotorOmega) > 1e-4) {
      // Scale high RPM visually so rotation remains legible at 60 FPS
      const visualOmega = Math.sign(this.rotorOmega) * Math.min(18, Math.abs(this.rotorOmega) * 0.15);
      this.rotorMesh.rotation.y += visualOmega * dt;
    }
    if (this.haloMeshes.length > 0) {
      const pulse = 0.55 + 0.45 * Math.sin(this.overlayClock * 6.0);
      for (const ring of this.haloMeshes) {
        (ring.material as THREE.MeshBasicMaterial).opacity = pulse;
      }
    }
  }
}
