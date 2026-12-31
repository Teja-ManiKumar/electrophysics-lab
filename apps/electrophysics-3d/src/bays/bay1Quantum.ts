import * as THREE from 'three';
import { deriveAll } from './quantum/rigSpec.mjs';
import { QUANTUM_RIG_SPEC_JSON } from './quantum/specSource.js';
import { buildCryostatRig } from './quantum/cryostatRig.js';
import { buildMziRig } from './quantum/mziRig.js';
import { buildTweezerRig } from './quantum/tweezerRig.js';
import type { QuantumRigGeometry } from './quantum/rigTypes.js';

export type Bay1Mode = 'fridge' | 'mzi' | 'tweezer';

export interface Bay1StudioTelemetry {
  mode: 'qasm' | 'hybrid' | 'qec' | 'mps' | null;
  requestId: string | null;
  provenance: string | null;
  purity: number | null;
  mixingChamberMk: number | null;
  qecFrameQubits: number | null;
  qecSyndromePopcount: number | null;
  mpsBondMax: number | null;
  mpsTruncationNorm: number | null;
}

export interface Bay1ModalityReadout {
  mode: Bay1Mode;
  provenance: 'SIMULATED_PHYSICS_MODEL' | 'SIMULATED_OPTICAL_MODEL' | 'SIMULATED_QUANTUM_MODEL';
  sourceId: string;
  pulseLevel: number;
  fridge: {
    stageTempsK: number[];
    mixingChamberMk: number;
    quenched: boolean;
    alTcK: number;
    flangeCount: number;
    smaCollarCount: number;
    strapCollarCount: number;
  };
  mzi: {
    heaterPowerMw: number;
    piPowerMw: number;
    phaseRad: number;
    barTransmission: number;
    crossTransmission: number;
    wavelengthNm: number;
    hasPhysicalCladding: boolean;
  };
  tweezer: {
    atomCount: number;
    blockadeHaloCount: number;
    rydbergDrive: number;
    rydbergWavelengthNm: number;
    trapWavelengthNm: number;
    vacuumTorr: number;
    cfFlangeCount: number;
  };
}

export class Bay1Quantum {
  readonly group = new THREE.Group();
  readonly specSource = QUANTUM_RIG_SPEC_JSON;
  readonly geometry: QuantumRigGeometry;
  stageTempsK: number[];
  private activeMode: Bay1Mode = 'fridge';
  private studioTelemetry: Bay1StudioTelemetry = {
    mode: null,
    requestId: null,
    provenance: null,
    purity: null,
    mixingChamberMk: null,
    qecFrameQubits: null,
    qecSyndromePopcount: null,
    mpsBondMax: null,
    mpsTruncationNorm: null,
  };
  private modes: Record<Bay1Mode, THREE.Group>;
  private modeGroups: THREE.Group[];
  private fridgePlates: THREE.Mesh[] = [];
  private atomGrid?: THREE.InstancedMesh;
  private qubitHolo?: THREE.Mesh;
  private coldLight: THREE.PointLight;
  private superconductingTransitionK: number;
  private blochGroups: THREE.Group[] = [];
  private blochArrows: THREE.Group[] = [];
  private blochPurityShells: THREE.Mesh[] = [];
  private pulseBeam?: THREE.Mesh;
  pulseBeamLevel = 0;

  // Live optical/tweezer model parameters (explicitly simulation-labeled).
  private mziHeaterPowerMw = 2.5;
  private readonly mziPiPowerMw = 5.0;
  private tweezerRydbergDrive = 0.5;
  private mziFieldShader?: THREE.ShaderMaterial;
  private tweezerWaistShader?: THREE.ShaderMaterial;

  constructor() {
    this.geometry = deriveAll(QUANTUM_RIG_SPEC_JSON);
    this.stageTempsK = [...this.geometry.stageTempsK];
    this.superconductingTransitionK = this.geometry.superconductingTransitionK;

    const fridge = buildCryostatRig(this.geometry);
    const mzi = buildMziRig(this.geometry);
    const tweezer = buildTweezerRig(this.geometry);
    mzi.visible = false;
    tweezer.visible = false;
    this.modes = { fridge, mzi, tweezer };
    this.modeGroups = [fridge, mzi, tweezer];
    this.group.add(fridge, mzi, tweezer);

    this.mziFieldShader = mzi.userData.opticalFieldShader as THREE.ShaderMaterial | undefined;
    this.tweezerWaistShader = tweezer.userData.opticalWaistShader as THREE.ShaderMaterial | undefined;

    this.coldLight = new THREE.PointLight(0x6fc8ff, 1.1, 5.0, 2);
    this.coldLight.position.set(0, this.geometry.transmon.dieCenterYCm + 0.65, 0);
    this.group.add(this.coldLight);

    this.buildBlochSpheres();
    this.setBlochOverlay(false);
    this.buildPulseBeam();
    this.collectFridgePlates(fridge);
    this.qubitHolo = (fridge.getObjectByName('qubitHolo') as THREE.Mesh) ?? undefined;
    this.atomGrid = (tweezer.getObjectByName('atomGrid') as THREE.InstancedMesh) ?? undefined;
    this.setMziHeaterPowerMw(this.mziHeaterPowerMw);
    this.setTweezerRydbergDrive(this.tweezerRydbergDrive);
  }

  private collectFridgePlates(fridge: THREE.Group): void {
    this.fridgePlates = this.geometry.cryostat.stages
      .map((s) => fridge.getObjectByName(s.name))
      .filter((m): m is THREE.Mesh => m instanceof THREE.Mesh);
  }

  private buildBlochSpheres(): void {
    const r = this.geometry.bloch.sphereRadiusCm;
    for (const position of this.geometry.bloch.positions) {
      const g = new THREE.Group();
      g.position.set(position[0], position[1], position[2]);
      const shell = new THREE.Mesh(
        new THREE.SphereGeometry(r, 20, 14),
        new THREE.MeshStandardMaterial({ color: 0x2a5a80, wireframe: true, transparent: true, opacity: 0.4 })
      );
      g.add(shell);
      const equator = new THREE.Mesh(
        new THREE.TorusGeometry(r, 0.006, 6, 40),
        new THREE.MeshBasicMaterial({ color: 0x3a7ab0, transparent: true, opacity: 0.5 })
      );
      equator.rotation.x = Math.PI / 2;
      g.add(equator);
      const axis = new THREE.Mesh(
        new THREE.CylinderGeometry(0.006, 0.006, r * 2 + 0.06, 6),
        new THREE.MeshBasicMaterial({ color: 0x5a8ab8, transparent: true, opacity: 0.5 })
      );
      g.add(axis);
      const purity = new THREE.Mesh(
        new THREE.SphereGeometry(r, 16, 12),
        new THREE.MeshStandardMaterial({ color: 0x62d0ff, transparent: true, opacity: 0.22, roughness: 0.3 })
      );
      g.add(purity);
      this.blochPurityShells.push(purity);
      const arrow = new THREE.Group();
      const shaft = new THREE.Mesh(
        new THREE.CylinderGeometry(0.022, 0.022, 0.34, 8),
        new THREE.MeshStandardMaterial({ color: 0xffc46b, emissive: 0x8a6b1d, emissiveIntensity: 0.8 })
      );
      shaft.position.y = 0.17;
      arrow.add(shaft);
      const tip = new THREE.Mesh(
        new THREE.ConeGeometry(0.05, 0.12, 10),
        new THREE.MeshStandardMaterial({ color: 0xffc46b, emissive: 0x8a6b1d, emissiveIntensity: 1 })
      );
      tip.position.y = 0.4;
      arrow.add(tip);
      g.add(arrow);
      this.blochArrows.push(arrow);
      this.blochGroups.push(g);
      this.group.add(g);
    }
  }

  private buildPulseBeam(): void {
    const beam = new THREE.Mesh(
      new THREE.CylinderGeometry(0.05, 0.02, 1.6, 10, 1, true),
      new THREE.MeshBasicMaterial({ color: 0xffc46b, transparent: true, opacity: 0, side: THREE.DoubleSide })
    );
    beam.position.set(-0.9, 1.3, 0.35);
    beam.rotation.z = 0.7;
    beam.name = 'pulseBeam';
    this.group.add(beam);
    this.pulseBeam = beam;
  }

  setBlochState(index: number, x: number, y: number, z: number, purity: number): void {
    if (index < 0 || index >= this.blochArrows.length) return;
    const arrow = this.blochArrows[index];
    const v = new THREE.Vector3(x, z, -y);
    const len = v.length();
    if (len > 1e-4) {
      arrow.quaternion.setFromUnitVectors(new THREE.Vector3(0, 1, 0), v.clone().normalize());
      arrow.scale.setScalar(Math.min(1.15, Math.max(0.15, len)));
    }
    const shell = this.blochPurityShells[index];
    const p = Math.max(0.33, Math.min(1, purity));
    shell.scale.setScalar(0.33 + 0.67 * p);
    (shell.material as THREE.MeshStandardMaterial).opacity = 0.1 + 0.25 * p;
  }

  /** Drive beam intensity 0..1 following the pulse envelope; also modulates active MZI/tweezer optics. */
  setPulseLevel(level: number): void {
    const clamped = Math.max(0, Math.min(1, Number.isFinite(level) ? level : 0));
    this.pulseBeamLevel = clamped;
    if (this.pulseBeam) {
      (this.pulseBeam.material as THREE.MeshBasicMaterial).opacity = 0.65 * clamped;
    }
    if (this.mziFieldShader) {
      this.mziFieldShader.uniforms.uIntensity.value = 0.38 + 0.32 * clamped;
    }
    if (this.tweezerWaistShader) {
      this.tweezerWaistShader.uniforms.uIntensity.value = 0.3 + 0.35 * Math.max(this.tweezerRydbergDrive, clamped);
    }
  }

  /** Set MZI thermo-optic heater power (mW) and update optical phase & arm brightness. */
  setMziHeaterPowerMw(powerMw: number): void {
    if (!Number.isFinite(powerMw) || powerMw < 0) {
      throw new RangeError(`Invalid MZI heater power (mW): ${String(powerMw)}`);
    }
    this.mziHeaterPowerMw = Math.min(25, powerMw);
    const phase = (Math.PI * this.mziHeaterPowerMw) / this.mziPiPowerMw;
    const bar = Math.cos(phase / 2) ** 2;
    const cross = Math.sin(phase / 2) ** 2;
    if (this.mziFieldShader) {
      this.mziFieldShader.uniforms.uPhase.value = phase;
    }
    const wg0 = this.modes.mzi.getObjectByName('mzi-waveguide-0') as THREE.Mesh | undefined;
    const wg1 = this.modes.mzi.getObjectByName('mzi-waveguide-1') as THREE.Mesh | undefined;
    if (wg0) (wg0.material as THREE.MeshStandardMaterial).emissiveIntensity = 0.45 + 0.55 * bar;
    if (wg1) (wg1.material as THREE.MeshStandardMaterial).emissiveIntensity = 0.45 + 0.55 * cross;
    const h0 = this.modes.mzi.getObjectByName('mzi-heater-0') as THREE.Mesh | undefined;
    if (h0) {
      const hm = h0.material as THREE.MeshStandardMaterial;
      hm.emissive.setHex(0xd96b27);
      hm.emissiveIntensity = Math.min(0.55, (this.mziHeaterPowerMw / this.mziPiPowerMw) * 0.48);
    }
  }

  /** Set neutral-atom Rydberg laser excitation drive 0..1 and update waist + blockade halos. */
  setTweezerRydbergDrive(drive: number): void {
    if (!Number.isFinite(drive) || drive < 0 || drive > 1) {
      throw new RangeError(`Invalid tweezer Rydberg drive: ${String(drive)}`);
    }
    this.tweezerRydbergDrive = drive;
    if (this.tweezerWaistShader) {
      this.tweezerWaistShader.uniforms.uIntensity.value = 0.25 + 0.4 * drive;
    }
    const halos = this.modes.tweezer.getObjectByName('blockade-halos') as THREE.InstancedMesh | undefined;
    if (halos) {
      (halos.material as THREE.MeshBasicMaterial).opacity = 0.1 + 0.24 * drive;
    }
  }

  setBlochOverlay(on: boolean): void {
    for (const g of this.blochGroups) g.visible = on;
  }

  setMode(mode: Bay1Mode): void {
    this.activeMode = mode;
    for (const key of Object.keys(this.modes) as Bay1Mode[]) {
      this.modes[key].visible = key === mode;
    }
  }

  getMode(): Bay1Mode {
    return this.activeMode;
  }

  /** Live modality readout across all three quantum rigs with honest simulation provenance. */
  getModalityReadout(): Bay1ModalityReadout {
    const baseIdx = this.geometry.cryostat.stages.length - 1;
    const mixingK = this.stageTempsK[baseIdx] ?? 0.015;
    const phase = (Math.PI * this.mziHeaterPowerMw) / this.mziPiPowerMw;
    let flangeCount = 0;
    let cfFlangeCount = 0;
    this.modes.fridge.traverse((o) => { if (o.name.startsWith('cryo-flange-')) flangeCount++; });
    this.modes.tweezer.traverse((o) => { if (o.name.startsWith('uhv-cf-flange-')) cfFlangeCount++; });
    const sma = this.modes.fridge.getObjectByName('cryo-sma-collars') as THREE.InstancedMesh | undefined;
    const clamps = this.modes.fridge.getObjectByName('cryo-strap-collars') as THREE.InstancedMesh | undefined;

    return {
      mode: this.activeMode,
      provenance:
        this.activeMode === 'fridge'
          ? 'SIMULATED_PHYSICS_MODEL'
          : this.activeMode === 'mzi'
          ? 'SIMULATED_OPTICAL_MODEL'
          : 'SIMULATED_QUANTUM_MODEL',
      sourceId: this.geometry.sourceId,
      pulseLevel: Number(this.pulseBeamLevel.toFixed(4)),
      fridge: {
        stageTempsK: [...this.stageTempsK],
        mixingChamberMk: Number((mixingK * 1000).toFixed(2)),
        quenched: mixingK >= this.superconductingTransitionK,
        alTcK: this.superconductingTransitionK,
        flangeCount,
        smaCollarCount: sma?.count ?? 0,
        strapCollarCount: clamps?.count ?? 0,
      },
      mzi: {
        heaterPowerMw: this.mziHeaterPowerMw,
        piPowerMw: this.mziPiPowerMw,
        phaseRad: Number(phase.toFixed(6)),
        barTransmission: Number((Math.cos(phase / 2) ** 2).toFixed(6)),
        crossTransmission: Number((Math.sin(phase / 2) ** 2).toFixed(6)),
        wavelengthNm: 1550,
        hasPhysicalCladding: Boolean(this.modes.mzi.getObjectByName('mzi-silica-cladding')),
      },
      tweezer: {
        atomCount: this.geometry.tweezer.atoms.positions.length,
        blockadeHaloCount: this.geometry.tweezer.halos.positions.length,
        rydbergDrive: this.tweezerRydbergDrive,
        rydbergWavelengthNm: 480,
        trapWavelengthNm: 780.24,
        vacuumTorr: 1e-10,
        cfFlangeCount,
      },
    };
  }

  /** WP-8.4: Bind admitted Quantum Studio results directly into 3D bay visuals & live readout. */
  applyStudioTelemetry(patch: {
    mode: 'qasm' | 'hybrid' | 'qec' | 'mps';
    requestId: string;
    provenance: string;
    blochVectors?: number[][];
    purity?: number;
    stageTempK?: number;
    qecFrameQubits?: number;
    qecSyndromePopcount?: number;
    mpsBondMax?: number;
    mpsTruncationNorm?: number;
  }): void {
    const purity = typeof patch.purity === 'number' && Number.isFinite(patch.purity) ? patch.purity : 1;
    if (Array.isArray(patch.blochVectors)) {
      patch.blochVectors.slice(0, this.blochArrows.length).forEach((vec, idx) => {
        if (Array.isArray(vec) && vec.length >= 3) {
          this.setBlochState(idx, Number(vec[0]) || 0, Number(vec[1]) || 0, Number(vec[2]) || 0, purity);
        }
      });
      this.setPulseLevel(0.85);
    }
    if (typeof patch.stageTempK === 'number' && Number.isFinite(patch.stageTempK)) {
      const nextTemps = this.stageTempsK.length > 0 ? [...this.stageTempsK] : [300, 4, 0.1, 0.015];
      nextTemps[nextTemps.length - 1] = patch.stageTempK;
      this.setStageTemps(nextTemps);
    }
    if (patch.mode === 'qec' && typeof patch.qecSyndromePopcount === 'number') {
      this.setPulseLevel(Math.min(1, 0.25 + patch.qecSyndromePopcount * 0.08));
    }
    if (patch.mode === 'mps' && typeof patch.mpsBondMax === 'number') {
      this.setTweezerRydbergDrive(Math.min(1, Math.max(0.15, patch.mpsBondMax / 16)));
    }
    this.studioTelemetry = {
      mode: patch.mode,
      requestId: patch.requestId,
      provenance: patch.provenance,
      purity: typeof patch.purity === 'number' ? Number(patch.purity.toFixed(6)) : this.studioTelemetry.purity,
      mixingChamberMk:
        typeof patch.stageTempK === 'number'
          ? Number((patch.stageTempK * 1000).toFixed(2))
          : this.studioTelemetry.mixingChamberMk,
      qecFrameQubits: patch.qecFrameQubits ?? this.studioTelemetry.qecFrameQubits,
      qecSyndromePopcount: patch.qecSyndromePopcount ?? this.studioTelemetry.qecSyndromePopcount,
      mpsBondMax: patch.mpsBondMax ?? this.studioTelemetry.mpsBondMax,
      mpsTruncationNorm:
        typeof patch.mpsTruncationNorm === 'number'
          ? Number(patch.mpsTruncationNorm.toExponential(3))
          : this.studioTelemetry.mpsTruncationNorm,
    };
  }

  getStudioTelemetry(): Bay1StudioTelemetry {
    return { ...this.studioTelemetry };
  }

    setStageTemps(tempsK: number[]): void {
    this.stageTempsK = tempsK;
    for (let i = 0; i < this.fridgePlates.length && i < tempsK.length; i++) {
      const mat = this.fridgePlates[i].material as THREE.MeshStandardMaterial;
      const t = tempsK[i];
      if (t <= 4) {
        mat.emissive.setHex(0x16303f);
        mat.emissiveIntensity = 0.16;
      } else if (t < 100) {
        mat.emissive.setHex(0x6a5a1f);
        mat.emissiveIntensity = 0.2;
      } else if (t < 1200) {
        mat.emissive.setHex(0x9a5a12);
        mat.emissiveIntensity = 0.65;
      } else {
        mat.emissive.setHex(0xb32020);
        mat.emissiveIntensity = 1.2;
      }
    }
    if (this.qubitHolo) {
      const baseIdx = this.geometry.cryostat.stages.length - 1;
      const t = tempsK[baseIdx] ?? this.superconductingTransitionK / 80;
      const alive = t < this.superconductingTransitionK;
      const mat = this.qubitHolo.material as THREE.MeshStandardMaterial;
      mat.opacity = alive ? 0.45 : 0.06;
      mat.emissiveIntensity = alive ? 0.35 : 0.05;
      this.coldLight.intensity = alive ? 1.1 : 0.15;
      this.coldLight.color.setHex(alive ? 0x6fc8ff : 0xff5030);
    }
  }

  update(dt: number, time: number): void {
    if (this.qubitHolo?.visible) {
      this.qubitHolo.rotation.y += dt * 0.6;
      this.qubitHolo.rotation.x = Math.sin(time * 0.6) * 0.12;
    }
    if (this.modes.mzi.visible && this.mziFieldShader) {
      this.mziFieldShader.uniforms.uTime.value = time;
    }
    if (this.modes.tweezer.visible && this.tweezerWaistShader) {
      this.tweezerWaistShader.uniforms.uTime.value = time;
    }
  }
}
