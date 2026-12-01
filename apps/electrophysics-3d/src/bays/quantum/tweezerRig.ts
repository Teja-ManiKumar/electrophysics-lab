import * as THREE from 'three';
import {
  materialFor,
  emissiveMaterialFor,
  beamMaterialFor,
  opticalGlassMaterial,
  createOpticalFieldShader,
} from './quantumMaterials.js';
import type { QuantumRigGeometry } from './rigTypes.js';
import { createMachinedFlange } from '../cadGeometry.js';

/**
 * WP-5.4 / WP-7.5 — Neutral-atom UHV chamber + optical tweezer array with
 * machined CF viewport flanges, anti-reflective borosilicate glass and coherent
 * optical waist shader while keeping the 8x8 87Rb lattice & blockade halos legible and pickable.
 */
export function buildTweezerRig(g: QuantumRigGeometry): THREE.Group {
  const group = new THREE.Group();
  const tw = g.tweezer;

  const table = new THREE.Mesh(
    new THREE.BoxGeometry(tw.table.widthCm, tw.table.thicknessCm, tw.table.depthCm),
    materialFor(tw.table.material)
  );
  table.position.y = tw.table.topYCm - tw.table.thicknessCm / 2;
  table.castShadow = true;
  table.receiveShadow = true;
  table.name = 'tweezer-table';
  group.add(table);

  // UHV chamber cutaway shell (non-blocking raycast so internal 87Rb lattice stays interactive).
  const chamberY = tw.chamber.centerYCm;
  const shellMat = new THREE.MeshPhysicalMaterial({
    color: 0x5a626c,
    metalness: 0.65,
    roughness: 0.22,
    clearcoat: 0.35,
    transparent: true,
    opacity: 0.22,
    side: THREE.DoubleSide,
    depthWrite: false,
    name: 'uhv-chamber-steel',
  });
  const shell = new THREE.Mesh(
    new THREE.CylinderGeometry(
      tw.chamber.radiusCm,
      tw.chamber.radiusCm,
      tw.chamber.heightCm,
      36,
      1,
      true,
      0,
      Math.PI * 2
    ),
    shellMat
  );
  shell.position.y = chamberY;
  shell.renderOrder = 2;
  shell.name = 'uhv-chamber-shell';
  shell.raycast = () => {}; // never block picking of atoms or blockade halos
  group.add(shell);

  const lid = new THREE.Mesh(
    new THREE.CylinderGeometry(tw.chamber.radiusCm, tw.chamber.radiusCm, tw.chamber.wallThicknessCm, 36),
    materialFor(tw.chamber.material)
  );
  lid.position.y = chamberY + tw.chamber.heightCm / 2;
  lid.name = 'uhv-chamber-lid';
  group.add(lid);

  const baseRing = new THREE.Mesh(
    new THREE.TorusGeometry(tw.chamber.radiusCm, tw.chamber.wallThicknessCm, 8, 36),
    materialFor(tw.chamber.material)
  );
  baseRing.rotation.x = Math.PI / 2;
  baseRing.position.y = tw.chamber.baseYCm;
  baseRing.name = 'uhv-chamber-base-ring';
  group.add(baseRing);

  // Physical borosilicate glass viewports + machined ConFlat (CF) bolted vacuum flanges.
  const glassMat = opticalGlassMaterial('uhv-viewport-glass', 1.47, 0.2, 0xddecf8);
  const cfSteelMat = materialFor({
    colorHex: 0xa2aab5,
    metalness: 0.92,
    roughness: 0.26,
    clearcoat: 0,
    label: 'cf-flange-steel',
  });
  for (let v = 0; v < tw.chamber.viewportCount; v++) {
    const angle = (v / tw.chamber.viewportCount) * Math.PI * 2;
    const vx = Math.cos(angle) * tw.chamber.radiusCm;
    const vz = Math.sin(angle) * tw.chamber.radiusCm;

    const viewport = new THREE.Mesh(
      new THREE.CylinderGeometry(tw.chamber.viewportRadiusCm, tw.chamber.viewportRadiusCm, tw.chamber.wallThicknessCm * 0.8, 20),
      glassMat
    );
    viewport.position.set(vx, tw.chamber.viewportYCm, vz);
    viewport.rotation.z = Math.PI / 2;
    viewport.rotation.y = -angle;
    viewport.name = `uhv-viewport-${v}`;
    viewport.raycast = () => {}; // transparent optical window never blocks internal atom picks
    group.add(viewport);

    const cfFlange = createMachinedFlange(
      tw.chamber.viewportRadiusCm * 1.32,
      tw.chamber.viewportRadiusCm * 0.96,
      tw.chamber.wallThicknessCm * 1.15,
      8
    );
    cfFlange.position.set(vx, tw.chamber.viewportYCm, vz);
    cfFlange.rotation.z = Math.PI / 2;
    cfFlange.rotation.y = -angle;
    cfFlange.name = `uhv-cf-flange-${v}`;
    cfFlange.traverse((o) => {
      const m = o as THREE.Mesh;
      if (m.isMesh) {
        m.material = cfSteelMat;
        m.castShadow = false;
      }
    });
    group.add(cfFlange);
  }

  // 8x8 87Rb tweezer lattice.
  const atomMat = emissiveMaterialFor(tw.atoms.material, 1.6);
  const grid = new THREE.InstancedMesh(new THREE.SphereGeometry(tw.atoms.radiusCm, 10, 8), atomMat, tw.atoms.positions.length);
  const dummy = new THREE.Object3D();
  tw.atoms.positions.forEach((p, i) => {
    dummy.position.set(p.x, tw.atoms.planeYCm, p.z);
    dummy.updateMatrix();
    grid.setMatrixAt(i, dummy.matrix);
  });
  grid.name = 'atomGrid';
  group.add(grid);

  // Rydberg blockade halos.
  const haloMat = beamMaterialFor(tw.atoms.material.colorHex, 0.18, 'blockade-halos');
  const halos = new THREE.InstancedMesh(
    new THREE.RingGeometry(tw.halos.innerRadiusCm, tw.halos.radiusCm, 20),
    haloMat,
    tw.halos.positions.length
  );
  tw.halos.positions.forEach((p, i) => {
    dummy.position.set(p.x, tw.halos.planeYCm, p.z);
    dummy.rotation.set(0, 0, 0);
    dummy.rotation.x = -Math.PI / 2;
    dummy.updateMatrix();
    halos.setMatrixAt(i, dummy.matrix);
  });
  halos.name = 'blockade-halos';
  group.add(halos);

  // Rydberg 480 nm excitation beam + focus cones + coherent optical waist shader.
  const ryd = tw.lasers.rydberg;
  const rydMat = beamMaterialFor(ryd.colorHex, 0.35, 'laser-rydberg-480nm');
  const rydberg = new THREE.Mesh(new THREE.CylinderGeometry(ryd.beamRadiusCm, ryd.beamRadiusCm, ryd.lengthCm, 10), rydMat);
  rydberg.rotation.z = Math.PI / 2;
  rydberg.position.set(0, ryd.planeYCm, 0);
  rydberg.name = 'laser-rydberg-beam';
  group.add(rydberg);

  const waistShader = createOpticalFieldShader(ryd.colorHex, 'tweezer-optical-waist-shader');
  group.userData.opticalWaistShader = waistShader;
  const waist = new THREE.Mesh(
    new THREE.CylinderGeometry(ryd.beamRadiusCm * 2.4, ryd.beamRadiusCm * 2.4, ryd.lengthCm * 0.85, 12, 1, true),
    waistShader
  );
  waist.rotation.z = Math.PI / 2;
  waist.position.set(0, ryd.planeYCm, 0);
  waist.name = 'tweezer-optical-waist';
  waist.raycast = () => {};
  group.add(waist);

  for (const side of [-1, 1]) {
    const cone = new THREE.Mesh(
      new THREE.ConeGeometry(ryd.coneRadiusCm, ryd.coneLengthCm, 12),
      beamMaterialFor(ryd.colorHex, 0.22, 'laser-rydberg-cone')
    );
    cone.rotation.z = side > 0 ? Math.PI / 2 : -Math.PI / 2;
    cone.position.set(side * (ryd.lengthCm / 2 - ryd.coneLengthCm / 2), ryd.planeYCm, 0);
    cone.name = `laser-rydberg-cone-${side > 0 ? 'p' : 'n'}`;
    group.add(cone);
  }

  // Trap 780.24 nm tweezer beam.
  const trap = tw.lasers.trap;
  const trapMat = beamMaterialFor(trap.colorHex, 0.3, 'laser-trap-780nm');
  const trapBeam = new THREE.Mesh(new THREE.CylinderGeometry(trap.beamRadiusCm, trap.beamRadiusCm, trap.lengthCm, 8), trapMat);
  trapBeam.rotation.x = Math.PI / 2;
  trapBeam.position.set(0, trap.planeYCm, 0);
  trapBeam.name = 'laser-trap-beam';
  group.add(trapBeam);

  return group;
}
