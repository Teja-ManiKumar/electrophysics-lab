import * as THREE from 'three';
import { materialFor, emissiveMaterialFor, opticalGlassMaterial, createOpticalFieldShader } from './quantumMaterials.js';
import type { QuantumRigGeometry } from './rigTypes.js';

/**
 * WP-5.4 / WP-7.5 — Silicon photonic MZI chip with physical silica optical cladding,
 * machined fiber ferrules and live thermo-optic optical field shaders.
 */
export function buildMziRig(g: QuantumRigGeometry): THREE.Group {
  const group = new THREE.Group();
  const m = g.mzi;
  const y = m.die.mountYCm;

  const die = new THREE.Mesh(
    new THREE.BoxGeometry(m.die.widthCm, m.die.thicknessCm, m.die.heightCm),
    materialFor(m.die.substrate)
  );
  die.position.y = y;
  die.castShadow = true;
  die.receiveShadow = true;
  die.name = 'mzi-die';
  group.add(die);

  // Waveguide arms (1550 nm C-band glow) + coherent optical field shader sleeves.
  const waveMat = emissiveMaterialFor(m.waveguides.material, 1.4);
  const opticalShader = createOpticalFieldShader(m.waveguides.material.colorHex, 'mzi-optical-field-shader');
  group.userData.opticalFieldShader = opticalShader;

  m.waveguides.paths.forEach((path, i) => {
    const pts = path.map((p) => new THREE.Vector3(p.x, y + m.die.thicknessCm / 2, p.z));
    const curve = new THREE.CatmullRomCurve3(pts);
    const tube = new THREE.Mesh(
      new THREE.TubeGeometry(curve, 32, m.waveguides.tubeRadiusCm, 8, false),
      waveMat.clone()
    );
    tube.name = `mzi-waveguide-${i}`;
    group.add(tube);

    const field = new THREE.Mesh(
      new THREE.TubeGeometry(curve, 32, m.waveguides.tubeRadiusCm * 2.15, 8, false),
      opticalShader
    );
    field.name = `mzi-optical-field-${i}`;
    field.raycast = () => {}; // non-blocking optical aura
    group.add(field);
  });

  // Directional coupler block at the arm split (brushed gold).
  const coupler = new THREE.Mesh(
    new THREE.BoxGeometry(m.coupler.lengthCm, m.coupler.heightCm, m.coupler.zSizeCm),
    materialFor(m.coupler.material)
  );
  coupler.position.set(m.coupler.position.x, y + m.die.thicknessCm / 2 + m.coupler.heightCm / 2, m.coupler.position.z);
  coupler.name = 'mzi-coupler';
  group.add(coupler);

  // Thermo-optic heater pads over the waveguide arms (clone mat so drive updates glow per arm).
  const baseHeaterMat = materialFor(m.heaters.material);
  m.heaters.pads.forEach((pad, i) => {
    const heaterMat = baseHeaterMat.clone();
    const heater = new THREE.Mesh(
      new THREE.BoxGeometry(pad.lengthCm, pad.heightCm, pad.widthCm),
      heaterMat
    );
    heater.position.set(pad.xCm, y + m.die.thicknessCm / 2 + pad.heightCm / 2, pad.zCm);
    heater.name = `mzi-heater-${i}`;
    group.add(heater);
  });

  // Edge grating couplers (exact WP-5.4 fin counts) + machined optical fiber ferrules.
  const finGeo = new THREE.BoxGeometry(m.gratings.finThicknessCm, m.gratings.finHeightCm, m.gratings.finWidthCm);
  const ferruleMat = materialFor({
    colorHex: 0xaeb6c2,
    metalness: 0.9,
    roughness: 0.25,
    clearcoat: 0,
    label: 'mzi-ferrule-steel',
  });
  m.gratings.positions.forEach((pos, gi) => {
    for (let f = 0; f < m.gratings.finCount; f++) {
      const fin = new THREE.Mesh(finGeo, materialFor(m.waveguides.material));
      fin.position.set(
        pos.x + (f - (m.gratings.finCount - 1) / 2) * m.gratings.finThicknessCm * 2.5,
        y + m.die.thicknessCm / 2 + m.gratings.finHeightCm / 2,
        pos.z
      );
      fin.name = `mzi-grating-${gi}`;
      group.add(fin);
    }
    const sign = pos.x < 0 ? -1 : 1;
    const ferrule = new THREE.Mesh(
      new THREE.CylinderGeometry(0.036, 0.036, 0.16, 14),
      ferruleMat
    );
    ferrule.rotation.z = Math.PI / 2;
    ferrule.position.set(pos.x + sign * 0.12, y + m.die.thicknessCm / 2 + 0.03, pos.z);
    ferrule.name = `mzi-fiber-port-${gi}`;
    group.add(ferrule);
  });

  // Physical SiO2 upper cladding optical glass (clearcoat, IOR 1.46, non-occluding raycast).
  const claddingMat = opticalGlassMaterial('mzi-silica-cladding-glass', 1.46, 0.18, 0xdff0ff);
  const cladding = new THREE.Mesh(
    new THREE.BoxGeometry(m.die.widthCm * 0.96, 0.045, m.die.heightCm * 0.94),
    claddingMat
  );
  cladding.position.set(0, y + m.die.thicknessCm / 2 + 0.048, 0);
  cladding.renderOrder = 3;
  cladding.name = 'mzi-silica-cladding';
  cladding.raycast = () => {}; // keep waveguides, coupler and heaters directly pickable
  group.add(cladding);

  return group;
}
