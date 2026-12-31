import * as THREE from 'three';
import { MAT, makeBreadboardTexture } from './materials.js';
import { createBeveledSlab, createCoaxBundle, createMachinedFlange } from './cadGeometry.js';

interface TracerPulse {
  curve: THREE.CatmullRomCurve3;
  offset: number;
  speed: number;
  mesh: THREE.Mesh;
}

/**
 * Dedicated Multiphysics Lab 3D testbench rig:
 *  - Chamfered anodized aluminum optical breadboard baseplate on 4 flanged feet
 *  - Electrical domain chassis with instanced heatsink fins & gold binding posts
 *  - Thermal calorimeter block (OFHC copper, bolted stainless flange, ceramic spacers)
 *  - Mechanical actuator / flexure stage (stainless rails, micrometer barrel, brass ring)
 *  - Semi-rigid metallic coupling conduits with animated energy-transfer tracer pulses
 */
export class BayMultiphysics {
  readonly group = new THREE.Group();
  private ownedGeometries: THREE.BufferGeometry[] = [];
  private ownedMaterials: THREE.Material[] = [];
  private ownedTextures: THREE.Texture[] = [];
  private disposableGroups: Array<{ dispose(): void }> = [];
  private tracers: TracerPulse[] = [];
  private elapsed = 0;

  constructor() {
    this.group.name = 'bay-multiphysics';
    this.buildBaseplate();
    this.buildElectricalModule();
    this.buildThermalModule();
    this.buildMechanicalModule();
    this.buildCouplingBuses();
  }

  private trackGeo<T extends THREE.BufferGeometry>(g: T): T {
    this.ownedGeometries.push(g);
    return g;
  }

  private trackMat<T extends THREE.Material>(m: T): T {
    this.ownedMaterials.push(m);
    return m;
  }

  private buildBaseplate(): void {
    const breadboardTex = makeBreadboardTexture();
    breadboardTex.repeat.set(3, 2);
    this.ownedTextures.push(breadboardTex);

    const baseMat = this.trackMat(
      new THREE.MeshPhysicalMaterial({
        color: 0xffffff,
        map: breadboardTex,
        metalness: 0.62,
        roughness: 0.56,
        clearcoat: 0.14,
        clearcoatRoughness: 0.48,
      })
    );
    const base = new THREE.Mesh(this.trackGeo(createBeveledSlab(5.6, 0.24, 3.2, 0.045)), baseMat);
    base.position.y = 0.62;
    base.castShadow = true;
    base.receiveShadow = true;
    base.name = 'multiphysics-dae-bench';
    this.group.add(base);

    // Subtle brushed-steel perimeter trim frame under the chamfered edge
    const trim = new THREE.Mesh(this.trackGeo(createBeveledSlab(5.48, 0.04, 3.08, 0.012)), MAT.matteSteel);
    trim.position.y = 0.48;
    trim.name = 'multiphysics-bench-skirt';
    this.group.add(trim);

    // 4 machined flanged isolation feet grounding the optical plate at y = 0
    const legGeo = this.trackGeo(new THREE.CylinderGeometry(0.11, 0.14, 0.44, 16));
    const padGeo = this.trackGeo(new THREE.CylinderGeometry(0.17, 0.18, 0.06, 16));
    const rubberMat = this.trackMat(new THREE.MeshStandardMaterial({ color: 0x111419, roughness: 0.92, metalness: 0.08 }));
    for (const [dx, dz] of [
      [-2.35, -1.2],
      [2.35, -1.2],
      [-2.35, 1.2],
      [2.35, 1.2],
    ]) {
      const collar = createMachinedFlange(0.24, 0.11, 0.055, 6);
      collar.position.set(dx, 0.455, dz);
      collar.name = 'multiphysics-foot-flange';
      this.disposableGroups.push(collar);
      this.group.add(collar);

      const leg = new THREE.Mesh(legGeo, MAT.stainless);
      leg.position.set(dx, 0.24, dz);
      leg.castShadow = true;
      this.group.add(leg);

      const rubberFoot = new THREE.Mesh(padGeo, rubberMat);
      rubberFoot.position.set(dx, 0.03, dz);
      this.group.add(rubberFoot);
    }
  }

  private buildElectricalModule(): void {
    const cx = -1.75;
    const cz = 0;

    // Beveled dark-graphite instrument chassis (keeps exact hover name fmi-node-electrical)
    const chassisMat = this.trackMat(
      new THREE.MeshPhysicalMaterial({
        color: 0x1b222c,
        metalness: 0.68,
        roughness: 0.34,
        clearcoat: 0.24,
        clearcoatRoughness: 0.36,
      })
    );
    const chassis = new THREE.Mesh(this.trackGeo(createBeveledSlab(1.22, 0.62, 1.18, 0.045)), chassisMat);
    chassis.position.set(cx, 1.05, cz);
    chassis.castShadow = true;
    chassis.receiveShadow = true;
    chassis.name = 'fmi-node-electrical';
    this.group.add(chassis);

    // Top brushed aluminum finned heatsink array (InstancedMesh, 1 draw call)
    const finCount = 8;
    const finGeo = this.trackGeo(createBeveledSlab(0.055, 0.16, 0.78, 0.01));
    const fins = new THREE.InstancedMesh(finGeo, MAT.aluHeatSpreader, finCount);
    const dummy = new THREE.Object3D();
    for (let i = 0; i < finCount; i++) {
      const fx = cx - 0.39 + i * (0.78 / (finCount - 1));
      dummy.position.set(fx, 1.43, cz - 0.08);
      dummy.rotation.set(0, 0, 0);
      dummy.updateMatrix();
      fins.setMatrixAt(i, dummy.matrix);
    }
    fins.instanceMatrix.needsUpdate = true;
    fins.castShadow = true;
    fins.name = 'fmi-electrical-heatsink';
    this.group.add(fins);

    // Twin gold SMA / binding-post terminals on front bezel
    const postGeo = this.trackGeo(new THREE.CylinderGeometry(0.068, 0.068, 0.14, 16));
    const boreGeo = this.trackGeo(new THREE.CylinderGeometry(0.032, 0.032, 0.15, 12));
    const boreMat = this.trackMat(new THREE.MeshStandardMaterial({ color: 0x0b0d11, roughness: 0.9 }));
    for (const dx of [-0.28, 0.28]) {
      const post = new THREE.Mesh(postGeo, MAT.goldPolished);
      post.rotation.x = Math.PI / 2;
      post.position.set(cx + dx, 1.02, cz + 0.62);
      const bore = new THREE.Mesh(boreGeo, boreMat);
      bore.rotation.x = Math.PI / 2;
      bore.position.set(cx + dx, 1.02, cz + 0.63);
      this.group.add(post, bore);
    }

    // Sleek cyan telemetry status strip (preserves fmi-node-electrical-sensor)
    const stripMat = this.trackMat(
      new THREE.MeshStandardMaterial({
        color: 0x38bdf8,
        emissive: 0x38bdf8,
        emissiveIntensity: 0.95,
        metalness: 0.25,
        roughness: 0.22,
      })
    );
    const strip = new THREE.Mesh(this.trackGeo(createBeveledSlab(0.88, 0.045, 0.06, 0.01)), stripMat);
    strip.position.set(cx, 1.38, cz + 0.44);
    strip.name = 'fmi-node-electrical-sensor';
    this.group.add(strip);
  }

  private buildThermalModule(): void {
    const cx = 0;
    const cz = -0.55;

    // 4 ceramic thermal insulator corner spacers seating the calorimeter on the baseplate
    const ceramicMat = this.trackMat(
      new THREE.MeshStandardMaterial({ color: 0xd8dee9, metalness: 0.04, roughness: 0.62 })
    );
    const spacerGeo = this.trackGeo(new THREE.CylinderGeometry(0.085, 0.085, 0.09, 14));
    for (const [dx, dz] of [
      [-0.44, -0.44],
      [0.44, -0.44],
      [-0.44, 0.44],
      [0.44, 0.44],
    ]) {
      const spacer = new THREE.Mesh(spacerGeo, ceramicMat);
      spacer.position.set(cx + dx, 0.785, cz + dz);
      this.group.add(spacer);
    }

    // Machined OFHC copper calorimeter block (preserves fmi-node-thermal)
    const block = new THREE.Mesh(
      this.trackGeo(createBeveledSlab(1.16, 0.56, 1.16, 0.042)),
      MAT.ofhcCopper
    );
    block.position.set(cx, 1.09, cz);
    block.castShadow = true;
    block.receiveShadow = true;
    block.name = 'fmi-node-thermal';
    this.group.add(block);

    // Upper bolted stainless clamp flange
    const flange = createMachinedFlange(0.46, 0.24, 0.08, 8);
    flange.position.set(cx, 1.40, cz);
    flange.name = 'fmi-thermal-flange';
    this.disposableGroups.push(flange);
    this.group.add(flange);

    // Recessed copper sample core visible through the flange bore
    const core = new THREE.Mesh(this.trackGeo(new THREE.CylinderGeometry(0.22, 0.22, 0.06, 24)), MAT.goldPolished);
    core.position.set(cx, 1.385, cz);
    this.group.add(core);

    // Amber telemetry status strip (preserves fmi-node-thermal-sensor)
    const stripMat = this.trackMat(
      new THREE.MeshStandardMaterial({
        color: 0xf59e0b,
        emissive: 0xf59e0b,
        emissiveIntensity: 0.9,
        metalness: 0.22,
        roughness: 0.24,
      })
    );
    const strip = new THREE.Mesh(this.trackGeo(createBeveledSlab(0.84, 0.045, 0.06, 0.01)), stripMat);
    strip.position.set(cx, 1.39, cz + 0.48);
    strip.name = 'fmi-node-thermal-sensor';
    this.group.add(strip);
  }

  private buildMechanicalModule(): void {
    const cx = 1.75;
    const cz = 0;

    // Brushed stainless precision stage base (preserves fmi-node-mechanical)
    const base = new THREE.Mesh(
      this.trackGeo(createBeveledSlab(1.22, 0.36, 1.18, 0.04)),
      MAT.stainless
    );
    base.position.set(cx, 0.92, cz);
    base.castShadow = true;
    base.receiveShadow = true;
    base.name = 'fmi-node-mechanical';
    this.group.add(base);

    // Dual linear guide rails running front-to-back
    const railGeo = this.trackGeo(new THREE.CylinderGeometry(0.055, 0.055, 1.04, 14));
    for (const dx of [-0.36, 0.36]) {
      const rail = new THREE.Mesh(railGeo, MAT.matteSteel);
      rail.rotation.x = Math.PI / 2;
      rail.position.set(cx + dx, 1.15, cz);
      rail.castShadow = true;
      this.group.add(rail);
    }

    // Flexure carriage sliding block riding on the guide rails
    const carriage = new THREE.Mesh(
      this.trackGeo(createBeveledSlab(0.92, 0.22, 0.62, 0.025)),
      MAT.plasticDark
    );
    carriage.position.set(cx, 1.24, cz - 0.05);
    carriage.castShadow = true;
    this.group.add(carriage);

    // Machined micrometer barrel + brass locking ring protruding right (+X)
    const shaft = new THREE.Mesh(this.trackGeo(new THREE.CylinderGeometry(0.06, 0.06, 0.32, 16)), MAT.stainless);
    shaft.rotation.z = Math.PI / 2;
    shaft.position.set(cx + 0.72, 1.02, cz);
    const lockRing = new THREE.Mesh(this.trackGeo(new THREE.CylinderGeometry(0.09, 0.09, 0.055, 18)), MAT.brushedGold);
    lockRing.rotation.z = Math.PI / 2;
    lockRing.position.set(cx + 0.64, 1.02, cz);
    const thimble = new THREE.Mesh(this.trackGeo(new THREE.CylinderGeometry(0.11, 0.11, 0.22, 20)), MAT.matteSteel);
    thimble.rotation.z = Math.PI / 2;
    thimble.position.set(cx + 0.90, 1.02, cz);
    this.group.add(shaft, lockRing, thimble);

    // Emerald telemetry status strip (preserves fmi-node-mechanical-sensor)
    const stripMat = this.trackMat(
      new THREE.MeshStandardMaterial({
        color: 0x34d399,
        emissive: 0x34d399,
        emissiveIntensity: 0.9,
        metalness: 0.22,
        roughness: 0.24,
      })
    );
    const strip = new THREE.Mesh(this.trackGeo(createBeveledSlab(0.76, 0.045, 0.06, 0.01)), stripMat);
    strip.position.set(cx, 1.37, cz + 0.2);
    strip.name = 'fmi-node-mechanical-sensor';
    this.group.add(strip);
  }

  private buildCouplingBuses(): void {
    const specs: Array<{ name: string; pts: THREE.Vector3[]; color: number; speed: number }> = [
      {
        name: 'fmi-bus-elec-therm',
        pts: [
          new THREE.Vector3(-1.14, 1.04, -0.08),
          new THREE.Vector3(-0.92, 1.18, -0.45),
          new THREE.Vector3(-0.58, 1.04, -0.55),
        ],
        color: 0x38bdf8,
        speed: 0.48,
      },
      {
        name: 'fmi-bus-therm-mech',
        pts: [
          new THREE.Vector3(0.58, 1.04, -0.55),
          new THREE.Vector3(0.92, 1.18, -0.45),
          new THREE.Vector3(1.14, 1.02, -0.08),
        ],
        color: 0xf59e0b,
        speed: 0.42,
      },
      {
        name: 'fmi-bus-mech-elec',
        pts: [
          new THREE.Vector3(1.45, 0.92, 0.59),
          new THREE.Vector3(0.65, 0.96, 1.12),
          new THREE.Vector3(-0.65, 0.96, 1.12),
          new THREE.Vector3(-1.45, 0.92, 0.59),
        ],
        color: 0x34d399,
        speed: 0.36,
      },
    ];

    const pulseGeo = this.trackGeo(new THREE.SphereGeometry(0.064, 12, 10));
    for (const spec of specs) {
      const curve = new THREE.CatmullRomCurve3(spec.pts);
      const bundle = createCoaxBundle(curve, 0.04, 4);
      bundle.name = spec.name;
      bundle.traverse((o) => {
        if (o instanceof THREE.Mesh && o.name === 'coax jacket') {
          o.name = spec.name;
        }
      });
      this.disposableGroups.push(bundle);
      this.group.add(bundle);

      const pulseMat = this.trackMat(
        new THREE.MeshStandardMaterial({
          color: spec.color,
          emissive: spec.color,
          emissiveIntensity: 1.45,
          metalness: 0.15,
          roughness: 0.2,
        })
      );
      for (let i = 0; i < 2; i++) {
        const pulse = new THREE.Mesh(pulseGeo, pulseMat);
        pulse.name = `${spec.name}-pulse-${i}`;
        pulse.raycast = () => {};
        const initT = i * 0.5;
        pulse.position.copy(curve.getPointAt(initT));
        this.group.add(pulse);
        this.tracers.push({ curve, offset: initT, speed: spec.speed, mesh: pulse });
      }
    }
  }

  update(dt: number, playing: boolean): void {
    if (!playing || !this.group.visible) return;
    this.elapsed += Math.min(0.1, Math.max(0, dt));
    for (const tr of this.tracers) {
      const t = (tr.offset + this.elapsed * tr.speed) % 1;
      tr.mesh.position.copy(tr.curve.getPointAt(t));
    }
  }

  dispose(): void {
    for (const d of this.disposableGroups.splice(0)) d.dispose();
    for (const g of this.ownedGeometries.splice(0)) g.dispose();
    for (const m of this.ownedMaterials.splice(0)) m.dispose();
    for (const t of this.ownedTextures.splice(0)) t.dispose();
    this.tracers.length = 0;
    this.group.clear();
  }
}
