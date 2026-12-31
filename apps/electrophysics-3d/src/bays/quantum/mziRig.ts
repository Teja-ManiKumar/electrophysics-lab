import * as THREE from 'three';
import { materialFor, emissiveMaterialFor, opticalGlassMaterial, createOpticalFieldShader } from './quantumMaterials.js';
import { createBeveledSlab } from '../cadGeometry.js';
import { MAT } from '../materials.js';
import type { QuantumRigGeometry } from './rigTypes.js';

/**
 * WP-5.4 / WP-7.5 — Silicon photonic MZI chip with beveled dark silicon-nitride
 * substrate, physical silica optical cladding, machined V-groove fiber ferrules
 * with gold collars, and calibrated thermo-optic heaters.
 */
export function buildMziRig(g: QuantumRigGeometry): THREE.Group {
  const group = new THREE.Group();
  const m = g.mzi;
  const y = m.die.mountYCm;
  const dieBevel = Math.min(0.035, Math.min(m.die.widthCm, m.die.thicknessCm, m.die.heightCm) * 0.25);

  const die = new THREE.Mesh(
    createBeveledSlab(m.die.widthCm, m.die.thicknessCm, m.die.heightCm, dieBevel),
    MAT.siliconDie
  );
  die.position.y = y;
  die.castShadow = true;
  die.receiveShadow = true;
  die.name = 'mzi-die';
  group.add(die);

  // Subtle dark silicon-nitride optical deck framing the waveguide arms.
  const deckBevel = Math.min(0.012, Math.min(m.die.widthCm * 0.9, 0.032, m.die.heightCm * 0.84) * 0.28);
  const nitrideDeck = new THREE.Mesh(
    createBeveledSlab(m.die.widthCm * 0.9, 0.032, m.die.heightCm * 0.84, deckBevel),
    MAT.waferDark
  );
  nitrideDeck.position.y = y + m.die.thicknessCm / 2 + 0.012;
  nitrideDeck.receiveShadow = true;
  nitrideDeck.name = 'mzi-nitride-deck';
  group.add(nitrideDeck);

  // Waveguide arms (1550 nm C-band glow, calibrated below bloom washout) + optical field sleeves.
  const waveMat = emissiveMaterialFor(m.waveguides.material, 0.85);
  const opticalShader = createOpticalFieldShader(m.waveguides.material.colorHex, 'mzi-optical-field-shader');
  opticalShader.uniforms.uIntensity.value = 0.28;
  group.userData.opticalFieldShader = opticalShader;

  m.waveguides.paths.forEach((path, i) => {
    const pts = path.map((p) => new THREE.Vector3(p.x, y + m.die.thicknessCm / 2 + 0.028, p.z));
    const curve = new THREE.CatmullRomCurve3(pts);
    const tube = new THREE.Mesh(
      new THREE.TubeGeometry(curve, 32, m.waveguides.tubeRadiusCm, 8, false),
      waveMat.clone()
    );
    tube.name = `mzi-waveguide-${i}`;
    group.add(tube);

    const field = new THREE.Mesh(
      new THREE.TubeGeometry(curve, 32, m.waveguides.tubeRadiusCm * 2.0, 8, false),
      opticalShader
    );
    field.name = `mzi-optical-field-${i}`;
    field.raycast = () => {}; // non-blocking optical aura
    group.add(field);
  });

  // Directional coupler block at the arm split (beveled brushed gold).
  const couplerBevel = Math.min(0.01, Math.min(m.coupler.lengthCm, m.coupler.heightCm, m.coupler.zSizeCm) * 0.25);
  const coupler = new THREE.Mesh(
    createBeveledSlab(m.coupler.lengthCm, m.coupler.heightCm, m.coupler.zSizeCm, couplerBevel),
    MAT.brushedGold
  );
  coupler.position.set(m.coupler.position.x, y + m.die.thicknessCm / 2 + 0.028 + m.coupler.heightCm / 2, m.coupler.position.z);
  coupler.castShadow = true;
  coupler.name = 'mzi-coupler';
  group.add(coupler);

  // Refined gold thermo-optic heater electrodes (cloned mat, emissive capped <= 0.55).
  m.heaters.pads.forEach((pad, i) => {
    const heaterMat = MAT.brushedGold.clone();
    heaterMat.emissive = new THREE.Color(0xd96b27);
    heaterMat.emissiveIntensity = 0.24;
    const hBevel = Math.min(0.008, Math.min(pad.lengthCm, pad.heightCm, pad.widthCm) * 0.25);
    const heater = new THREE.Mesh(
      createBeveledSlab(pad.lengthCm, pad.heightCm, pad.widthCm, hBevel),
      heaterMat
    );
    heater.position.set(pad.xCm, y + m.die.thicknessCm / 2 + 0.03 + pad.heightCm / 2, pad.zCm);
    heater.castShadow = true;
    heater.name = `mzi-heater-${i}`;
    group.add(heater);

    // Contact pad flanking wings for realistic phase-shifter probing
    for (const side of [-1, 1]) {
      const contact = new THREE.Mesh(
        new THREE.BoxGeometry(pad.lengthCm * 0.16, pad.heightCm * 0.85, pad.widthCm * 0.72),
        MAT.goldPolished
      );
      contact.position.set(
        pad.xCm + side * (pad.lengthCm * 0.58),
        y + m.die.thicknessCm / 2 + 0.03 + pad.heightCm * 0.42,
        pad.zCm
      );
      contact.name = `mzi-heater-pad-${i}-${side < 0 ? 'l' : 'r'}`;
      group.add(contact);
    }
  });

  // Edge grating couplers (exact WP-5.4 fin counts) + machined V-groove fiber ferrules with gold collars.
  const finGeo = new THREE.BoxGeometry(m.gratings.finThicknessCm, m.gratings.finHeightCm, m.gratings.finWidthCm);
  const vGrooveBlockGeo = createBeveledSlab(0.14, 0.075, 0.18, 0.012);
  const collarGeo = new THREE.CylinderGeometry(0.052, 0.052, 0.042, 16);
  collarGeo.rotateZ(Math.PI / 2);
  m.gratings.positions.forEach((pos, gi) => {
    for (let f = 0; f < m.gratings.finCount; f++) {
      const fin = new THREE.Mesh(finGeo, materialFor(m.waveguides.material));
      fin.position.set(
        pos.x + (f - (m.gratings.finCount - 1) / 2) * m.gratings.finThicknessCm * 2.5,
        y + m.die.thicknessCm / 2 + 0.028 + m.gratings.finHeightCm / 2,
        pos.z
      );
      fin.name = `mzi-grating-${gi}`;
      group.add(fin);
    }
    const sign = pos.x < 0 ? -1 : 1;
    const baseY = y + m.die.thicknessCm / 2 + 0.032;

    // Machined V-groove alignment block
    const vBlock = new THREE.Mesh(vGrooveBlockGeo, MAT.stainless);
    vBlock.position.set(pos.x + sign * 0.09, baseY, pos.z);
    vBlock.castShadow = true;
    vBlock.name = `mzi-vgroove-${gi}`;
    group.add(vBlock);

    // Cylindrical stainless optical ferrule
    const ferrule = new THREE.Mesh(
      new THREE.CylinderGeometry(0.034, 0.034, 0.22, 16),
      MAT.stainless
    );
    ferrule.rotation.z = Math.PI / 2;
    ferrule.position.set(pos.x + sign * 0.18, baseY + 0.018, pos.z);
    ferrule.name = `mzi-fiber-port-${gi}`;
    group.add(ferrule);

    // Gold retention collar seated around ferrule mouth
    const collar = new THREE.Mesh(collarGeo, MAT.goldPolished);
    collar.position.set(pos.x + sign * 0.145, baseY + 0.018, pos.z);
    collar.name = `mzi-fiber-collar-${gi}`;
    group.add(collar);
  });

  // Physical SiO2 upper cladding optical glass (clearcoat, IOR 1.46, non-occluding raycast).
  const claddingMat = opticalGlassMaterial('mzi-silica-cladding-glass', 1.46, 0.12, 0xc8def4);
  const cladding = new THREE.Mesh(
    new THREE.BoxGeometry(m.die.widthCm * 0.96, 0.042, m.die.heightCm * 0.94),
    claddingMat
  );
  cladding.position.set(0, y + m.die.thicknessCm / 2 + 0.068, 0);
  cladding.renderOrder = 3;
  cladding.name = 'mzi-silica-cladding';
  cladding.raycast = () => {}; // keep waveguides, coupler and heaters directly pickable
  group.add(cladding);

  return group;
}
