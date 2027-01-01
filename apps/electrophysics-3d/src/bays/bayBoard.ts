import * as THREE from 'three';
import {
  buildArduinoUnoDock,
  buildBreadboardBase,
  buildComponentMesh,
  buildJumperOrTraceMesh,
  buildPcbBase,
  type BoardComponent3D,
  type BoardJumper3D,
} from './board/breadboardGeometry.js';
import { buildSensorModuleMesh, type ActiveSensorVisual } from './board/sensorGeometry.js';
import type { BoardPhysicsOverlay } from './board/physicsOverlay.mjs';
import { UNO_HEADER_PINS, holeCoordsMm } from './board/schematicSync.js';
import { buildBoardAndUnoSnapPoints, findNearestBreadboardHole, type SnapPoint } from './board/boardSnap.mjs';
import { getAbsolutePads, type PcbAssembly } from './board/pcbLayoutModel.mjs';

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
  private arduinoDock: THREE.Group;
  private dynamicGroup = new THREE.Group();
  private sensorGroup = new THREE.Group();
  private overlayGroup = new THREE.Group();
  private interactionGroup = new THREE.Group();
  private pcbCadGroup = new THREE.Group();
  private unoLed13Mat: THREE.MeshStandardMaterial;
  private unoPwmLedMat: THREE.MeshStandardMaterial;
  private snapPoints: SnapPoint[] = [];
  private hoverRing: THREE.Mesh;
  private anchorRing: THREE.Mesh;
  private previewArc: THREE.Line;
  private selectionHalo: THREE.Mesh;
  private localSurfacePlane = new THREE.Plane(new THREE.Vector3(0, 1, 0), -1.06);
  private unoHeaderPlane = new THREE.Plane(new THREE.Vector3(0, 1, 0), -1.305);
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
    this.arduinoDock = buildArduinoUnoDock();
    this.unoLed13Mat = new THREE.MeshStandardMaterial({
      color: 0xf59e0b,
      emissive: 0xf59e0b,
      emissiveIntensity: 0.05,
      roughness: 0.25,
    });
    this.unoPwmLedMat = new THREE.MeshStandardMaterial({
      color: 0x38bdf8,
      emissive: 0x38bdf8,
      emissiveIntensity: 0.05,
      roughness: 0.25,
    });
    const led13 = new THREE.Mesh(new THREE.BoxGeometry(0.14, 0.06, 0.09), this.unoLed13Mat);
    led13.position.set(0.55, 0.34, -0.35);
    led13.name = 'uno-led-d13-builtin';
    const ledPwm = new THREE.Mesh(new THREE.BoxGeometry(0.14, 0.06, 0.09), this.unoPwmLedMat);
    ledPwm.position.set(0.55, 0.34, -0.18);
    ledPwm.name = 'uno-led-d6-pwm';
    this.arduinoDock.add(led13, ledPwm);
    this.dynamicGroup.name = 'board-dynamic-parts';
    this.group.add(this.breadboardBase);
    this.group.add(this.pcbBase);
    this.group.add(this.arduinoDock);
    this.sensorGroup.name = 'board-active-sensor';
    this.overlayGroup.name = 'board-physics-overlay';
    this.interactionGroup.name = 'board-3d-interaction';
    this.snapPoints = buildBoardAndUnoSnapPoints(holeCoordsMm, UNO_HEADER_PINS, 0.085);
    this.hoverRing = new THREE.Mesh(
      new THREE.RingGeometry(0.075, 0.125, 24),
      new THREE.MeshBasicMaterial({ color: 0x38bdf8, side: THREE.DoubleSide, transparent: true, opacity: 0.95 })
    );
    this.hoverRing.rotation.x = -Math.PI / 2;
    this.hoverRing.visible = false;
    this.anchorRing = new THREE.Mesh(
      new THREE.RingGeometry(0.08, 0.14, 24),
      new THREE.MeshBasicMaterial({ color: 0x22c55e, side: THREE.DoubleSide, transparent: true, opacity: 0.95 })
    );
    this.anchorRing.rotation.x = -Math.PI / 2;
    this.anchorRing.visible = false;
    this.previewArc = new THREE.Line(
      new THREE.BufferGeometry(),
      new THREE.LineBasicMaterial({ color: 0x38bdf8 })
    );
    this.previewArc.visible = false;
    this.selectionHalo = new THREE.Mesh(
      new THREE.RingGeometry(0.24, 0.34, 32),
      new THREE.MeshBasicMaterial({ color: 0xfacc15, side: THREE.DoubleSide, transparent: true, opacity: 0.92 })
    );
    this.selectionHalo.rotation.x = -Math.PI / 2;
    this.selectionHalo.visible = false;
    this.selectionHalo.name = 'board-crossprobe-halo';
    this.interactionGroup.add(this.hoverRing, this.anchorRing, this.previewArc, this.selectionHalo);
    this.group.add(this.dynamicGroup);
    this.group.add(this.sensorGroup);
    this.group.add(this.overlayGroup);
    this.group.add(this.interactionGroup);
    this.pcbCadGroup.name = 'board-pcb-cad-3d';
    this.pcbCadGroup.visible = false;
    this.group.add(this.pcbCadGroup);
    if (typeof window !== 'undefined') {
      window.addEventListener('ep:pcb-layout-sync', (ev: Event) => {
        const detail = (ev as CustomEvent<{ assembly?: PcbAssembly; violations?: Array<{ xMm: number; yMm: number }> }>).detail;
        if (detail?.assembly) this.syncPcbAssembly(detail.assembly, detail.violations ?? []);
      });
      window.addEventListener('ep:arduino-pin-state', (ev: Event) => {
        const detail = (ev as CustomEvent<{ pb5High?: boolean; pwmD6?: number }>).detail;
        if (!detail) return;
        this.unoLed13Mat.emissiveIntensity = detail.pb5High ? 2.4 : 0.05;
        const duty = typeof detail.pwmD6 === 'number' ? Math.max(0, Math.min(1, detail.pwmD6)) : 0;
        this.unoPwmLedMat.emissiveIntensity = 0.05 + duty * 2.2;
      });
    }
  }

  sync(state: Board3DSyncState): void {
    const pcbMode = state.viewMode === 'pcb';
    this.breadboardBase.visible = !pcbMode;
    this.pcbBase.visible = pcbMode;
    this.pcbCadGroup.visible = pcbMode;
    this.dynamicGroup.visible = !(pcbMode && this.pcbCadGroup.children.length > 0);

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

  /** Cast a world-space Three.js ray onto the breadboard surface and snap to the nearest socket. */
  pickHoleFromRay(worldRay: THREE.Ray): SnapPoint | null {
    this.group.updateMatrixWorld(true);
    const inv = new THREE.Matrix4().copy(this.group.matrixWorld).invert();
    const localRay = worldRay.clone().applyMatrix4(inv);

    // Check elevated Arduino Uno header plane first
    const unoHit = new THREE.Vector3();
    if (localRay.intersectPlane(this.unoHeaderPlane, unoHit)) {
      const unoPts = this.snapPoints.filter((p) => p.surface === 'uno');
      const snappedUno = findNearestBreadboardHole(unoHit.x, unoHit.z, unoPts, 0.24);
      if (snappedUno) {
        return { holeId: snappedUno.holeId, x: snappedUno.x, z: snappedUno.z, y: 1.314, surface: 'uno' };
      }
    }

    const hit = new THREE.Vector3();
    if (!localRay.intersectPlane(this.localSurfacePlane, hit)) return null;
    const boardPts = this.snapPoints.filter((p) => p.surface !== 'uno');
    const snapped = findNearestBreadboardHole(hit.x, hit.z, boardPts, 0.34);
    return snapped ? { holeId: snapped.holeId, x: snapped.x, z: snapped.z, y: 1.078, surface: 'breadboard' } : null;
  }

  /** Drive the 3D Arduino Uno R3 onboard PB5 (D13/L) SMD LED live from ep-avr sketch output. */
  setArduinoLedState(pb5High: boolean): void {
    const led = this.arduinoDock.getObjectByName('arduino-pb5-led') as THREE.Mesh | undefined;
    if (!led) return;
    const mat = led.material as THREE.MeshStandardMaterial;
    if (!mat) return;
    mat.emissiveIntensity = pb5High ? 3.4 : 0.12;
    mat.color.setHex(pb5High ? 0xfbbf24 : 0x78350f);
  }

  /** Render live 3D socket hover ring, locked Pin A ring, and parabolic rubber-band wire preview. */
  setInteractionPreview(opts: {
    hovered: SnapPoint | null;
    pending: SnapPoint | null;
    mode: 'place' | 'wire' | 'probe' | null;
    colorHex?: string;
  }): void {
    const modeColor =
      opts.mode === 'wire'
        ? (opts.colorHex ? new THREE.Color(opts.colorHex).getHex() : 0x22c55e)
        : opts.mode === 'probe'
          ? 0xf59e0b
          : 0x38bdf8;

    if (opts.hovered && opts.mode) {
      this.hoverRing.visible = true;
      this.hoverRing.position.set(opts.hovered.x, opts.hovered.y ?? 1.078, opts.hovered.z);
      (this.hoverRing.material as THREE.MeshBasicMaterial).color.setHex(modeColor);
    } else {
      this.hoverRing.visible = false;
    }

    if (opts.pending && (opts.mode === 'place' || opts.mode === 'wire')) {
      this.anchorRing.visible = true;
      this.anchorRing.position.set(opts.pending.x, opts.pending.y ?? 1.08, opts.pending.z);
      (this.anchorRing.material as THREE.MeshBasicMaterial).color.setHex(modeColor);
    } else {
      this.anchorRing.visible = false;
    }

    if (opts.pending && opts.hovered && (opts.mode === 'place' || opts.mode === 'wire')) {
      const a = new THREE.Vector3(opts.pending.x, opts.pending.y ?? 1.08, opts.pending.z);
      const b = new THREE.Vector3(opts.hovered.x, opts.hovered.y ?? 1.08, opts.hovered.z);
      const dist = a.distanceTo(b);
      const mid = a.clone().add(b).multiplyScalar(0.5);
      mid.y += Math.min(0.9, 0.18 + dist * 0.22);
      const curve = new THREE.QuadraticBezierCurve3(a, mid, b);
      this.previewArc.geometry.dispose();
      this.previewArc.geometry = new THREE.BufferGeometry().setFromPoints(curve.getPoints(20));
      (this.previewArc.material as THREE.LineBasicMaterial).color.setHex(modeColor);
      this.previewArc.visible = true;
    } else {
      this.previewArc.visible = false;
    }
  }

  /** Cross-probe highlight: place a pulsing selection halo around a 3D board component by id. */
  highlightComponent(compId: string | null): boolean {
    if (!compId) {
      this.selectionHalo.visible = false;
      return false;
    }
    const target = this.dynamicGroup.getObjectByName(`board-comp-${compId}`);
    if (!target) {
      this.selectionHalo.visible = false;
      return false;
    }
    const box = new THREE.Box3().setFromObject(target);
    const center = new THREE.Vector3();
    box.getCenter(center);
    const inv = new THREE.Matrix4().copy(this.group.matrixWorld).invert();
    center.applyMatrix4(inv);
    this.selectionHalo.position.set(center.x, 1.09, center.z);
    this.selectionHalo.visible = true;
    return true;
  }

  /** Advance animated 3D rotor and pulsing DRC violation halos. */
  tick(dt: number): void {
    this.overlayClock += dt;
    if (this.rotorMesh && Math.abs(this.rotorOmega) > 1e-4) {
      // Scale high RPM visually so rotation remains legible at 60 FPS
      const visualOmega = Math.sign(this.rotorOmega) * Math.min(18, Math.abs(this.rotorOmega) * 0.15);
      this.rotorMesh.rotation.y += visualOmega * dt;
    }
    if (this.selectionHalo.visible) {
      const s = 1 + 0.1 * Math.sin(this.overlayClock * 7.5);
      this.selectionHalo.scale.set(s, s, 1);
    }
    if (this.haloMeshes.length > 0) {
      const pulse = 0.55 + 0.45 * Math.sin(this.overlayClock * 6.0);
      for (const ring of this.haloMeshes) {
        (ring.material as THREE.MeshBasicMaterial).opacity = pulse;
      }
    }
  }

  /** v9.0 Track 1: Render live PCB footprints, copper tracks, vias, and DRC halos in 3D. */
  syncPcbAssembly(assembly: PcbAssembly, violations: Array<{ xMm: number; yMm: number }> = []): void {
    while (this.pcbCadGroup.children.length > 0) {
      this.pcbCadGroup.remove(this.pcbCadGroup.children[0]);
    }
    const S = 0.085;
    const cx = assembly.board.width_mm * 0.5;
    const cy = assembly.board.height_mm * 0.5;
    // Align tracks/vias/footprints directly onto pcb-fr4-substrate (y = 0.95, h = 0.18 -> top 1.04, bot 0.86).
    const yTop = 1.048;
    const yBot = 0.854;

    // Copper tracks
    for (const seg of assembly.board.segments) {
      const dx = (seg.x2_mm - seg.x1_mm) * S;
      const dz = (seg.y2_mm - seg.y1_mm) * S;
      const len = Math.max(0.02, Math.hypot(dx, dz));
      const mesh = new THREE.Mesh(
        new THREE.BoxGeometry(len, 0.014, Math.max(0.025, seg.width_mm * S)),
        new THREE.MeshStandardMaterial({
          color: seg.layer === 'BCu' ? 0x3b82f6 : seg.layer === 'FCu' ? 0xd97706 : 0x22c55e,
          metalness: 0.78,
          roughness: 0.28,
        })
      );
      mesh.position.set(
        ((seg.x1_mm + seg.x2_mm) * 0.5 - cx) * S,
        seg.layer === 'BCu' ? yBot : yTop,
        ((seg.y1_mm + seg.y2_mm) * 0.5 - cy) * S
      );
      mesh.rotation.y = -Math.atan2(dz, dx);
      mesh.name = `pcb-trace-${seg.net}-${seg.id}`;
      this.pcbCadGroup.add(mesh);
    }

    // Plated vias
    for (const v of assembly.board.vias) {
      const viaMesh = new THREE.Mesh(
        new THREE.CylinderGeometry(Math.max(0.02, (v.pad_diameter_mm * S) / 2), Math.max(0.02, (v.pad_diameter_mm * S) / 2), 0.196, 12),
        new THREE.MeshStandardMaterial({ color: 0xeab308, metalness: 0.85, roughness: 0.25 })
      );
      viaMesh.position.set((v.x_mm - cx) * S, 0.95, (v.y_mm - cy) * S);
      viaMesh.name = `pcb-via-${v.net}-${v.id}`;
      this.pcbCadGroup.add(viaMesh);
    }

    // 3D Footprints + Pads
    for (const fp of assembly.footprints) {
      const wx = (fp.x_mm - cx) * S;
      const wz = (fp.y_mm - cy) * S;
      const bodyH =
        fp.package === 'UsbCReceptacle' ? 0.26 :
        fp.package === 'To220' ? 0.45 :
        fp.package === 'MountingHoleM3' ? 0.04 :
        fp.package === 'Qfn24' || fp.package === 'Soic8' || fp.package === 'Dip8' ? 0.12 : 0.08;
      const bodyColor =
        fp.package === 'UsbCReceptacle' ? 0xcbd5e1 :
        fp.package === 'MountingHoleM3' ? 0xeab308 :
        fp.package === 'Smd1206' ? 0x22c55e : 0x1e293b;
      const body = new THREE.Mesh(
        new THREE.BoxGeometry(Math.max(0.08, fp.courtyard_w_mm * S * 0.72), bodyH, Math.max(0.08, fp.courtyard_h_mm * S * 0.72)),
        new THREE.MeshStandardMaterial({ color: bodyColor, metalness: fp.package === 'UsbCReceptacle' ? 0.85 : 0.2, roughness: 0.4 })
      );
      body.position.set(wx, (fp.bottom_side ? yBot - bodyH / 2 : yTop + bodyH / 2), wz);
      body.rotation.y = -(fp.rotation_deg * Math.PI) / 180;
      body.name = `pcb-part-${fp.refdes}-${fp.value}`;
      this.pcbCadGroup.add(body);

      for (const p of getAbsolutePads(fp)) {
        const padMesh = new THREE.Mesh(
          new THREE.BoxGeometry(Math.max(0.02, p.width_mm * S), 0.016, Math.max(0.02, p.height_mm * S)),
          new THREE.MeshStandardMaterial({ color: 0xf59e0b, metalness: 0.9, roughness: 0.2 })
        );
        padMesh.position.set((p.x_mm - cx) * S, p.bottom_side ? yBot : yTop + 0.004, (p.y_mm - cy) * S);
        this.pcbCadGroup.add(padMesh);
      }
    }

    // 3D DRC Violation Markers
    for (const v of violations) {
      const ring = new THREE.Mesh(
        new THREE.RingGeometry(0.10, 0.16, 20),
        new THREE.MeshBasicMaterial({ color: 0xef4444, side: THREE.DoubleSide, transparent: true, opacity: 0.9 })
      );
      ring.rotation.x = -Math.PI / 2;
      ring.position.set((v.xMm - cx) * S, yTop + 0.06, (v.yMm - cy) * S);
      this.pcbCadGroup.add(ring);
    }
    this.dynamicGroup.visible = !(this.pcbCadGroup.visible && this.pcbCadGroup.children.length > 0);
  }
}
