import * as THREE from 'three';
import { materialFor, emissiveMaterialFor } from './quantumMaterials.js';
import type { QuantumRigGeometry } from './rigTypes.js';
import { makeProbePin } from '../../engine/probes.js';
import { createMachinedFlange } from '../cadGeometry.js';

const UP = new THREE.Vector3(0, 1, 0);

/** Build the multi-stage dilution cryostat with machined flanges, thermal strap collars & SMA coax collars. */
export function buildCryostatRig(g: QuantumRigGeometry): THREE.Group {
  const group = new THREE.Group();
  const cryo = g.cryostat;
  const goldMat = materialFor(cryo.stages[0].material);
  const flangeGoldMat = materialFor({
    colorHex: cryo.stages[0].material.colorHex,
    metalness: 0.94,
    roughness: 0.2,
    clearcoat: 0.4,
    label: 'cryo-flange-gold',
  });
  const smaGoldMat = materialFor({
    colorHex: 0xdcb84a,
    metalness: 0.95,
    roughness: 0.18,
    clearcoat: 0.45,
    label: 'cryo-sma-gold',
  });
  const strapBrassMat = materialFor({
    colorHex: 0xcfa442,
    metalness: 0.93,
    roughness: 0.24,
    clearcoat: 0.3,
    label: 'cryo-strap-brass',
  });
  const steelBoltMat = materialFor({
    colorHex: 0x9aa2ad,
    metalness: 0.9,
    roughness: 0.28,
    clearcoat: 0,
    label: 'cf-flange-steel',
  });

  // Support frame rods + G10 spacers.
  const rodGeo = new THREE.CylinderGeometry(cryo.supportRods.radiusCm, cryo.supportRods.radiusCm, cryo.supportRods.lengthCm, 10);
  const rodMat = materialFor(cryo.supportRods.material);
  const rodRing = cryo.supportRods.ringRadiusCm;
  for (const dx of [-rodRing, rodRing]) {
    for (const dz of [-rodRing, rodRing]) {
      const rod = new THREE.Mesh(rodGeo, rodMat);
      rod.position.set(dx, cryo.supportRods.centerYCm, dz);
      rod.castShadow = true;
      rod.name = 'cryo-support-rod';
      group.add(rod);
    }
  }
  const spacerGeo = new THREE.CylinderGeometry(
    cryo.supportRods.spacers[0]?.radiusCm ?? cryo.supportRods.radiusCm,
    cryo.supportRods.spacers[0]?.radiusCm ?? cryo.supportRods.radiusCm,
    cryo.supportRods.spacers[0]?.thicknessCm ?? 0.03,
    10
  );
  const spacerMat = materialFor({ colorHex: 0x2e4a35, metalness: 0.1, roughness: 0.7, clearcoat: 0, label: 'G10-spacer' });
  for (const dx of [-rodRing, rodRing]) {
    for (const dz of [-rodRing, rodRing]) {
      for (const s of cryo.supportRods.spacers) {
        const spacer = new THREE.Mesh(spacerGeo, spacerMat);
        spacer.position.set(dx, s.yCm, dz);
        spacer.name = 'cryo-g10-spacer';
        group.add(spacer);
      }
    }
  }

  // Pulse-tube canister on top of the 300 K plate + machined mounting flange.
  const canister = new THREE.Mesh(
    new THREE.CylinderGeometry(cryo.canister.radiusCm, cryo.canister.radiusCm, cryo.canister.heightCm, 28),
    materialFor(cryo.canister.material)
  );
  canister.position.y = cryo.canister.centerYCm;
  canister.castShadow = true;
  canister.name = 'cryo-canister';
  group.add(canister);

  const canisterFlange = createMachinedFlange(
    cryo.canister.radiusCm * 1.18,
    cryo.canister.radiusCm * 0.94,
    0.045,
    10
  );
  canisterFlange.position.y = cryo.stages[0].yCm + cryo.stages[0].thicknessCm * 0.5 + 0.0225;
  canisterFlange.name = 'cryo-canister-flange';
  canisterFlange.traverse((o) => {
    const m = o as THREE.Mesh;
    if (!m.isMesh) return;
    m.material = m.name === 'socket-head fasteners' ? steelBoltMat : steelBoltMat;
  });
  group.add(canisterFlange);

  // Stage plates (chamfered brushed-gold LatheGeometry profiles matching exact stage dimensions)
  // + machined bolted perimeter flanges + perimeter recessed hex fasteners + cold-finger links.
  const stageBoltGeo = new THREE.CylinderGeometry(0.032, 0.032, 0.022, 6);
  const stageBoltMatrices: THREE.Matrix4[] = [];
  const boltDummy = new THREE.Object3D();
  for (let i = 0; i < cryo.stages.length; i++) {
    const s = cryo.stages[i];
    const half = s.thicknessCm * 0.5;
    const ch = Math.min(0.028, s.thicknessCm * 0.26, s.radiusCm * 0.045);
    const profile = [
      new THREE.Vector2(0, -half),
      new THREE.Vector2(s.radiusCm - ch, -half),
      new THREE.Vector2(s.radiusCm, -half + ch),
      new THREE.Vector2(s.radiusCm, half - ch),
      new THREE.Vector2(s.radiusCm - ch, half),
      new THREE.Vector2(0, half),
    ];
    const plateGeo = new THREE.LatheGeometry(profile, 48);
    plateGeo.computeVertexNormals();
    const plate = new THREE.Mesh(plateGeo, goldMat);
    plate.position.y = s.yCm;
    plate.castShadow = true;
    plate.receiveShadow = true;
    plate.name = s.name; // exact WP-5.4 contract
    group.add(plate);

    // Recessed hex fastener ring seated cleanly around each stage plate inner deck
    const boltCount = i === 0 ? 16 : 12;
    const boltRadius = s.radiusCm * 0.79;
    for (let b = 0; b < boltCount; b++) {
      const theta = (b / boltCount) * Math.PI * 2;
      boltDummy.position.set(
        Math.cos(theta) * boltRadius,
        s.yCm + half + 0.008,
        Math.sin(theta) * boltRadius
      );
      boltDummy.rotation.set(0, theta, 0);
      boltDummy.updateMatrix();
      stageBoltMatrices.push(boltDummy.matrix.clone());
    }

    // WP-7.5 machined bolted flange ring seated cleanly on the plate rim (separate object, never mutates stage-* bounds).
    const flangeThick = Math.max(0.024, s.thicknessCm * 0.36);
    const flange = createMachinedFlange(s.radiusCm * 0.985, s.radiusCm * 0.84, flangeThick, i === 0 ? 12 : 8);
    flange.position.y = s.yCm + s.thicknessCm * 0.5 + flangeThick * 0.45;
    flange.name = `cryo-flange-${s.name.replace('stage-', '')}`;
    flange.traverse((o) => {
      const m = o as THREE.Mesh;
      if (!m.isMesh) return;
      m.material = m.name === 'socket-head fasteners' ? steelBoltMat : flangeGoldMat;
      m.castShadow = false;
    });
    group.add(flange);

    if (i > 0) {
      const link = cryo.coldLinks[i - 1];
      const linkMesh = new THREE.Mesh(
        new THREE.CylinderGeometry(link.radiusCm, link.radiusCm, link.yFromCm - link.yToCm, 10),
        materialFor(link.material)
      );
      linkMesh.position.set(0, (link.yFromCm + link.yToCm) / 2, 0);
      linkMesh.name = `cryo-cold-link-${i - 1}`;
      group.add(linkMesh);
    }
  }
  const stageFasteners = new THREE.InstancedMesh(stageBoltGeo, steelBoltMat, stageBoltMatrices.length);
  stageBoltMatrices.forEach((m, idx) => stageFasteners.setMatrixAt(idx, m));
  stageFasteners.instanceMatrix.needsUpdate = true;
  stageFasteners.name = 'cryo-stage-fasteners';
  group.add(stageFasteners);

  // Braided OFHC thermal straps + instanced brass/gold clamp collars (1 draw call).
  const strapMat = materialFor(cryo.thermalStraps.material);
  const strapClampMatrices: THREE.Matrix4[] = [];
  const qRot = new THREE.Quaternion();
  const sOne = new THREE.Vector3(1, 1, 1);
  cryo.thermalStraps.routes.forEach((route, i) => {
    const pts = route.points.map((p) => new THREE.Vector3(p.x, p.y, p.z));
    const curve = new THREE.CatmullRomCurve3(pts);
    const strap = new THREE.Mesh(
      new THREE.TubeGeometry(curve, 20, cryo.thermalStraps.radiusCm, 8, false),
      strapMat
    );
    strap.castShadow = true;
    strap.name = `cryo-thermal-strap-${i}`;
    group.add(strap);
    for (const t of [0.18, 0.5, 0.82]) {
      qRot.setFromUnitVectors(UP, curve.getTangentAt(t).normalize());
      strapClampMatrices.push(new THREE.Matrix4().compose(curve.getPointAt(t), qRot, sOne));
    }
  });
  const strapClamps = new THREE.InstancedMesh(
    new THREE.CylinderGeometry(cryo.thermalStraps.radiusCm * 1.48, cryo.thermalStraps.radiusCm * 1.48, 0.055, 12),
    strapBrassMat,
    strapClampMatrices.length
  );
  strapClampMatrices.forEach((m, idx) => strapClamps.setMatrixAt(idx, m));
  strapClamps.instanceMatrix.needsUpdate = true;
  strapClamps.name = 'cryo-strap-collars';
  group.add(strapClamps);

  // Coaxial microwave lines (7 stainless bundles) + attenuator barrels (21) + instanced gold SMA collars (21).
  const coaxMat = materialFor(cryo.coaxLines.material);
  const barrelGeo = new THREE.CylinderGeometry(
    cryo.coaxLines.barrels[0]?.radiusCm ?? cryo.coaxLines.tubeRadiusCm,
    cryo.coaxLines.barrels[0]?.radiusCm ?? cryo.coaxLines.tubeRadiusCm,
    cryo.coaxLines.barrels[0]?.lengthCm ?? cryo.coaxLines.tubeRadiusCm,
    8
  );
  const barrelMat = emissiveMaterialFor(cryo.coaxLines.material, 0.35);
  const barrelInstances: THREE.Matrix4[] = [];
  const smaCollarMatrices: THREE.Matrix4[] = [];
  for (let i = 0; i < cryo.coaxLines.count; i++) {
    const angle = (i / cryo.coaxLines.count) * Math.PI * 2 + 0.3;
    const pts = cryo.coaxLines.waypoints(angle).map((p) => new THREE.Vector3(p.x, p.y, p.z));
    const curve = new THREE.CatmullRomCurve3(pts);
    const tube = new THREE.Mesh(new THREE.TubeGeometry(curve, 24, cryo.coaxLines.tubeRadiusCm, 8, false), coaxMat);
    tube.castShadow = true;
    tube.name = `cryo-coax-${i}`;
    group.add(tube);
    for (const b of cryo.coaxLines.barrels) {
      const m = new THREE.Matrix4();
      m.setPosition(Math.cos(angle) * b.ringRadiusCm, b.yCm, Math.sin(angle) * b.ringRadiusCm);
      barrelInstances.push(m);
    }
    for (const t of [0.14, 0.52, 0.88]) {
      qRot.setFromUnitVectors(UP, curve.getTangentAt(t).normalize());
      smaCollarMatrices.push(new THREE.Matrix4().compose(curve.getPointAt(t), qRot, sOne));
    }
  }
  const barrels = new THREE.InstancedMesh(barrelGeo, barrelMat, barrelInstances.length);
  barrelInstances.forEach((m, i) => barrels.setMatrixAt(i, m));
  barrels.name = 'cryo-attenuator-barrels';
  group.add(barrels);

  const smaCollars = new THREE.InstancedMesh(
    new THREE.CylinderGeometry(cryo.coaxLines.tubeRadiusCm * 1.8, cryo.coaxLines.tubeRadiusCm * 1.8, 0.048, 10),
    smaGoldMat,
    smaCollarMatrices.length
  );
  smaCollarMatrices.forEach((m, idx) => smaCollars.setMatrixAt(idx, m));
  smaCollars.instanceMatrix.needsUpdate = true;
  smaCollars.name = 'cryo-sma-collars';
  group.add(smaCollars);

  // Transmon die on the 15 mK mixing-chamber stage.
  group.add(buildTransmonDie(g));

  // Qubit coherence hologram above the base stage.
  const holoRadiusCm = g.transmon.sizeCm * 0.68;
  const holo = new THREE.Mesh(
    new THREE.IcosahedronGeometry(holoRadiusCm, 2),
    new THREE.MeshStandardMaterial({
      color: 0x62d0ff,
      emissive: 0x2a7fb8,
      emissiveIntensity: 0.35,
      wireframe: true,
      transparent: true,
      opacity: 0.45,
    })
  );
  holo.position.set(0, g.transmon.dieCenterYCm + holoRadiusCm * 1.9, 0);
  holo.name = 'qubitHolo';
  group.add(holo);

  const probe1 = makeProbePin(1.0, 0x62d0ff);
  probe1.position.set(-0.75, g.transmon.dieCenterYCm - 0.03, 0.45);
  probe1.name = 'cryo-probe-1';
  group.add(probe1);
  const probe2 = makeProbePin(1.0, 0xff9d5c);
  probe2.position.set(0.72, g.transmon.dieCenterYCm - 0.03, -0.42);
  probe2.name = 'cryo-probe-2';
  group.add(probe2);

  return group;
}

/** Dark sapphire substrate + 4x4 gold pads + 3 CPW resonators + 16 JJ markers. */
export function buildTransmonDie(g: QuantumRigGeometry): THREE.Group {
  const t = g.transmon;
  const dieGroup = new THREE.Group();

  const die = new THREE.Mesh(new THREE.BoxGeometry(t.sizeCm, t.thicknessCm, t.sizeCm), materialFor(t.substrate));
  die.position.y = t.dieCenterYCm;
  die.castShadow = true;
  die.name = 'transmon-die';
  dieGroup.add(die);

  const pads = new THREE.InstancedMesh(
    new THREE.BoxGeometry(t.pads.sizeCm, t.pads.thicknessCm, t.pads.sizeCm),
    materialFor(t.pads.material),
    t.pads.positions.length
  );
  const dummy = new THREE.Object3D();
  t.pads.positions.forEach((p, i) => {
    dummy.position.set(p.x, t.padsYCm, p.z);
    dummy.updateMatrix();
    pads.setMatrixAt(i, dummy.matrix);
  });
  pads.name = 'transmon-pads';
  dieGroup.add(pads);

  const cpwMat = materialFor(t.cpw.material);
  t.cpw.paths.forEach((path, i) => {
    const pts = path.map((p) => new THREE.Vector3(p.x, t.padsYCm, p.z));
    const tube = new THREE.Mesh(new THREE.TubeGeometry(new THREE.CatmullRomCurve3(pts), 32, t.cpw.tubeRadiusCm, 8, false), cpwMat);
    tube.name = `transmon-cpw-${i}`;
    dieGroup.add(tube);
  });

  const jj = new THREE.InstancedMesh(
    new THREE.BoxGeometry(t.junctions.sizeCm, t.junctions.thicknessCm, t.junctions.sizeCm),
    materialFor(t.junctions.material),
    t.junctions.positions.length
  );
  t.junctions.positions.forEach((p, i) => {
    dummy.position.set(p.x, t.junctionYCm, p.z);
    dummy.updateMatrix();
    jj.setMatrixAt(i, dummy.matrix);
  });
  jj.name = 'transmon-junctions';
  dieGroup.add(jj);

  return dieGroup;
}
