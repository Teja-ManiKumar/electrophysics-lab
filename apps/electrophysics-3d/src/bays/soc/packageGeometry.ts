// @ts-nocheck
// Plain ECMAScript so Node 20/22/24 unit tests and Vite execute the exact same
// spec-bound SoC package geometry and discrete view-mode transition logic.
import * as THREE from 'three';
import packages from '../../../../../data/cad-specs/02_pcb_bga_soc_packages.json';
import { createBeveledSlab, createBgaBallArray } from '../cadGeometry.js';

export const PACKAGE_VIEW_MODES = Object.freeze(['closed', 'cutaway', 'exploded']);
export const DEFAULT_PACKAGE_VIEW_MODE = 'cutaway';
export const PACKAGE_LID_TOLERANCE = 0.005;
export const PACKAGE_TRANSITION_DURATION_S = 0.32;

export const PACKAGE_LID_ENDPOINTS = Object.freeze({
  closed: 1.35,
  cutaway: 2.35,
  exploded: 3.15,
});

export const PACKAGE_EXPLODE_ENDPOINTS = Object.freeze({
  closed: 0,
  cutaway: 0,
  exploded: 1,
});

function positiveDim(v, name) {
  if (!Number.isFinite(v) || v <= 0 || v > 1000) {
    throw new RangeError(`Invalid SoC package dimension ${name}: ${String(v)}`);
  }
  return v;
}

export function validatePackageViewMode(mode) {
  if (typeof mode !== 'string' || !PACKAGE_VIEW_MODES.includes(mode)) {
    throw new RangeError(`Unknown SoC package view mode: ${String(mode)}`);
  }
  return mode;
}

export function isDieVisibleInMode(mode) {
  validatePackageViewMode(mode);
  return mode === 'cutaway' || mode === 'exploded';
}

export function createPackageTransitionState(initialMode = DEFAULT_PACKAGE_VIEW_MODE) {
  const mode = validatePackageViewMode(initialMode);
  const lidY = PACKAGE_LID_ENDPOINTS[mode];
  const explodeFactor = PACKAGE_EXPLODE_ENDPOINTS[mode];
  return {
    mode,
    startLidY: lidY,
    lidY,
    targetLidY: lidY,
    startExplode: explodeFactor,
    explodeFactor,
    targetExplode: explodeFactor,
    elapsed: PACKAGE_TRANSITION_DURATION_S,
    duration: PACKAGE_TRANSITION_DURATION_S,
    transitionComplete: true,
    dieVisible: isDieVisibleInMode(mode),
    tolerance: PACKAGE_LID_TOLERANCE,
  };
}

export function beginPackageTransition(state, nextMode) {
  const mode = validatePackageViewMode(nextMode);
  const targetLidY = PACKAGE_LID_ENDPOINTS[mode];
  const targetExplode = PACKAGE_EXPLODE_ENDPOINTS[mode];
  const alreadyAtTarget =
    state.mode === mode &&
    Math.abs(state.lidY - targetLidY) <= PACKAGE_LID_TOLERANCE &&
    Math.abs(state.explodeFactor - targetExplode) <= PACKAGE_LID_TOLERANCE;
  if (alreadyAtTarget) {
    state.lidY = targetLidY;
    state.explodeFactor = targetExplode;
    state.targetLidY = targetLidY;
    state.targetExplode = targetExplode;
    state.elapsed = state.duration;
    state.transitionComplete = true;
    state.dieVisible = isDieVisibleInMode(mode);
    return state;
  }
  state.mode = mode;
  state.startLidY = state.lidY;
  state.targetLidY = targetLidY;
  state.startExplode = state.explodeFactor;
  state.targetExplode = targetExplode;
  state.elapsed = 0;
  state.transitionComplete = false;
  // Die becomes visible immediately when opening away from closed; only marked
  // occluded once a closing transition settles or while seated closed.
  state.dieVisible = isDieVisibleInMode(mode);
  return state;
}

export function stepPackageTransition(state, dt) {
  if (state.transitionComplete) return state;
  const safeDt = Number.isFinite(dt) && dt > 0 ? Math.min(dt, 0.1) : 0;
  state.elapsed = Math.min(state.duration, state.elapsed + safeDt);
  const raw = state.duration > 0 ? state.elapsed / state.duration : 1;
  const smooth = raw * raw * (3 - 2 * raw);
  state.lidY = state.startLidY + (state.targetLidY - state.startLidY) * smooth;
  state.explodeFactor = state.startExplode + (state.targetExplode - state.startExplode) * smooth;
  if (raw >= 1 || (Math.abs(state.lidY - state.targetLidY) <= PACKAGE_LID_TOLERANCE &&
      Math.abs(state.explodeFactor - state.targetExplode) <= PACKAGE_LID_TOLERANCE)) {
    state.lidY = state.targetLidY;
    state.explodeFactor = state.targetExplode;
    state.elapsed = state.duration;
    state.transitionComplete = true;
    state.dieVisible = isDieVisibleInMode(state.mode);
  }
  return state;
}

export function snapshotPackageViewState(state) {
  return {
    mode: state.mode,
    lidY: Number(state.lidY.toFixed(6)),
    targetLidY: state.targetLidY,
    explodeFactor: Number(state.explodeFactor.toFixed(6)),
    transitionComplete: state.transitionComplete,
    dieVisible: state.dieVisible,
    tolerance: state.tolerance,
  };
}

/**
 * Derive scene-space package layout directly from sealed 02_pcb_bga_soc_packages.json
 * at 1 scene unit = 1 mm, centered on the die floorplan origin (0, 0).
 */
export function derivePackageSpec(spec = packages) {
  const ihs = spec.ihs_lid.dimensions_mm;
  const interposer = spec.interposer.dimensions_mm;
  const die = spec.soc_floorplan.die_size_mm;
  const bga = spec.bga_array;
  const cap = spec.smd_passives['0402_decoupling_cap'];

  const ihsW = positiveDim(ihs.w, 'ihs_lid.w');
  const ihsD = positiveDim(ihs.h, 'ihs_lid.h');
  const ihsT = positiveDim(ihs.t, 'ihs_lid.t');
  const interposerW = positiveDim(interposer.w, 'interposer.w');
  const interposerD = positiveDim(interposer.h, 'interposer.h');
  const dieW = positiveDim(die.w, 'die_size.w');
  const dieD = positiveDim(die.h, 'die_size.h');

  if (interposerW > ihsW || interposerD > ihsD) {
    throw new RangeError('Interposer dimensions exceed package IHS envelope');
  }
  if (dieW > interposerW || dieD > interposerD) {
    throw new RangeError('Die floorplan dimensions exceed silicon interposer envelope');
  }

  const blockById = Object.fromEntries(spec.soc_floorplan.blocks.map((b) => [b.id, b]));
  const mapBlock = (b) => {
    const w = positiveDim(b.size_mm.w, `${b.id}.w`);
    const d = positiveDim(b.size_mm.h, `${b.id}.h`);
    const cx = b.position_mm.x + w / 2 - dieW / 2;
    const cz = b.position_mm.y + d / 2 - dieD / 2;
    return { id: b.id, name: b.name, w, d, cx, cz, tiles: b.tiles ?? null, units: b.units ?? null };
  };

  const cpu = mapBlock(blockById.cpu);
  const tpu = mapBlock(blockById.tpu);
  const gpu = mapBlock(blockById.gpu);
  const mem0 = mapBlock(blockById.mem0);
  const mem1 = mapBlock(blockById.mem1);
  const npuSpec = spec.soc_floorplan.npu_swap;

  if (cpu.tiles !== 8) throw new RangeError(`Expected 8 CPU tiles, got ${cpu.tiles}`);
  if (tpu.tiles !== 64) throw new RangeError(`Expected 64 TPU tiles, got ${tpu.tiles}`);
  if (gpu.units !== 96) throw new RangeError(`Expected 96 GPU EUs, got ${gpu.units}`);

  const memMinX = Math.min(mem0.cx - mem0.w / 2, mem1.cx - mem1.w / 2);
  const memMaxX = Math.max(mem0.cx + mem0.w / 2, mem1.cx + mem1.w / 2);
  const memCenterX = (memMinX + memMaxX) / 2;
  const memCenterZ = (mem0.cz + mem1.cz) / 2;
  const memSpanW = memMaxX - memMinX;
  const memSpanD = Math.max(mem0.d, mem1.d);

  return {
    sourceId: spec.id,
    pcb: { w: ihsW, h: 0.24, d: ihsD, y: 0.5 },
    interposer: { w: interposerW, h: 0.14, d: interposerD, y: 0.69 },
    die: { w: dieW, d: dieD, baseY: 0.76 },
    ihs: {
      w: ihsW,
      d: ihsD,
      t: ihsT,
      wallWidth: 1.15,
      frameHeight: 0.24,
      skirtHeight: 0.22,
    },
    bga: {
      rows: bga.array.rows,
      cols: bga.array.cols,
      pitch: positiveDim(bga.ball_pitch_mm, 'bga.pitch'),
      radius: positiveDim(bga.ball_diameter_mm / 2, 'bga.radius'),
      y: 0.16,
      z: 2.35,
    },
    smdCaps: {
      count: cap.count_on_package,
      length: positiveDim(cap.body_l_mm, 'smd.length'),
      width: positiveDim(cap.body_w_mm, 'smd.width'),
    },
    blocks: {
      cpu,
      tpu,
      gpu,
      mem0,
      mem1,
      mem: {
        id: 'mem',
        w: memSpanW,
        d: memSpanD,
        cx: memCenterX,
        cz: memCenterZ,
        stacks: [
          { id: 'hbm-stack-0', localX: mem0.cx - memCenterX, localZ: mem0.cz - memCenterZ, w: mem0.w, d: mem0.d },
          { id: 'hbm-stack-1', localX: mem1.cx - memCenterX, localZ: mem1.cz - memCenterZ, w: mem1.w, d: mem1.d },
        ],
      },
      npu: {
        id: 'npu',
        name: npuSpec.name,
        w: positiveDim(npuSpec.size_mm.w, 'npu.w'),
        d: positiveDim(npuSpec.size_mm.h, 'npu.h'),
        // Seated in the open right-center interposer deck so it never collides
        // with GPU (z <= -0.8) or HBM stack 1 (z >= 1.4).
        cx: 3.15,
        cz: 0.25,
      },
    },
  };
}

/** Compute deterministic perimeter placements for the 12 SMD 0402 capacitors. */
export function computeSmdCapPlacements(layout) {
  const count = layout.smdCaps.count;
  const frontZ = layout.pcb.d / 2 - 0.5;
  const backZ = -frontZ;
  const sideX = layout.pcb.w / 2 - 0.55;
  const y = layout.pcb.y + layout.pcb.h / 2 + layout.smdCaps.width * 0.35;
  const coords = [
    [-3.6, y, frontZ, 0], [-1.2, y, frontZ, 0], [1.2, y, frontZ, 0], [3.6, y, frontZ, 0],
    [-3.6, y, backZ, 0], [-1.2, y, backZ, 0], [1.2, y, backZ, 0], [3.6, y, backZ, 0],
    [-sideX, y, -1.5, Math.PI / 2], [-sideX, y, 1.5, Math.PI / 2],
    [sideX, y, -1.5, Math.PI / 2], [sideX, y, 1.5, Math.PI / 2],
  ];
  return coords.slice(0, count).map(([x, py, z, rotY], index) => ({ index, x, y: py, z, rotY }));
}

/**
 * Build the ENIG FR-4 substrate, silicon interposer, 8x5 BGA solder ball array,
 * ENIG gold pads, and 12 perimeter SMD 0402 decoupling capacitors.
 */
export function createPackageBoardAssembly(layout, materials) {
  const root = new THREE.Group();
  root.name = 'soc-package-board';
  root.userData.packageSpecId = layout.sourceId;

  // Beveled FR-4 PCB substrate (12.5 x 0.24 x 9.0 mm)
  const pcb = new THREE.Mesh(
    createBeveledSlab(layout.pcb.w, layout.pcb.h, layout.pcb.d, 0.04),
    materials.pcbGreen
  );
  pcb.position.y = layout.pcb.y;
  pcb.receiveShadow = true;
  pcb.castShadow = true;
  pcb.name = 'pcb';
  pcb.userData.dimensionsMm = { w: layout.pcb.w, d: layout.pcb.d };
  root.add(pcb);

  // Beveled silicon interposer (10.0 x 0.14 x 7.0 mm)
  const interposer = new THREE.Mesh(
    createBeveledSlab(layout.interposer.w, layout.interposer.h, layout.interposer.d, 0.028),
    materials.interposerGrey
  );
  interposer.position.y = layout.interposer.y;
  interposer.receiveShadow = true;
  interposer.castShadow = true;
  interposer.name = 'silicon-interposer';
  interposer.userData.dimensionsMm = { w: layout.interposer.w, d: layout.interposer.d };
  root.add(interposer);

  // BGA solder ball array (8x5, pitch 0.8 mm, diameter 0.45 mm) using WP-7.2 builder
  const bga = createBgaBallArray(layout.bga.cols, layout.bga.rows, layout.bga.pitch, layout.bga.radius);
  bga.name = 'bga-ball-array';
  bga.position.set(0, layout.bga.y, layout.bga.z);
  const bgaMesh = bga.getObjectByName('solder balls');
  if (bgaMesh) bgaMesh.castShadow = false;
  bga.userData.bgaSpec = {
    cols: layout.bga.cols,
    rows: layout.bga.rows,
    pitchMm: layout.bga.pitch,
    diameterMm: layout.bga.radius * 2,
  };
  root.add(bga);

  // ENIG gold pads aligned to the front package edge
  const padCount = layout.bga.cols * layout.bga.rows;
  const pads = new THREE.InstancedMesh(new THREE.BoxGeometry(0.18, 0.015, 0.18), materials.enigGold, padCount);
  pads.name = 'enig-pad-array';
  const dummy = new THREE.Object3D();
  let pi = 0;
  for (let row = 0; row < layout.bga.rows; row++) {
    for (let col = 0; col < layout.bga.cols; col++) {
      const px = (col - (layout.bga.cols - 1) / 2) * layout.bga.pitch;
      const pz = layout.pcb.d / 2 - 0.9 - row * 0.12;
      dummy.position.set(px, layout.pcb.y + layout.pcb.h / 2 + 0.008, pz);
      dummy.rotation.set(0, 0, 0);
      dummy.updateMatrix();
      pads.setMatrixAt(pi++, dummy.matrix);
    }
  }
  pads.instanceMatrix.needsUpdate = true;
  root.add(pads);

  // 12 perimeter SMD 0402 decoupling capacitors (exact 1.0 x 0.5 mm footprint
  // from 02_pcb_bga_soc_packages.json) batched into 2 InstancedMeshes for 60 FPS iGPU.
  const placements = computeSmdCapPlacements(layout);
  const capL = layout.smdCaps.length;
  const capW = layout.smdCaps.width;
  const capH = capW * 0.7;
  const termW = capL * 0.22;
  const capGroup = new THREE.Group();
  capGroup.name = 'smd-0402-caps';
  capGroup.userData.footprintMm = { length: capL, width: capW, count: placements.length };

  const ceramicMat = new THREE.MeshStandardMaterial({ color: 0x977149, metalness: 0, roughness: 0.52 });
  const tinMat = new THREE.MeshStandardMaterial({ color: 0xbbc0c7, metalness: 0.9, roughness: 0.27 });
  const bodyLen = capL - 2 * termW;
  const bodyH = capH * 0.95;
  const bodyW = capW * 0.96;
  const bodies = new THREE.InstancedMesh(
    createBeveledSlab(bodyLen, bodyH, bodyW, Math.min(0.025, Math.min(bodyLen, bodyH, bodyW) * 0.2)),
    ceramicMat,
    placements.length
  );
  bodies.name = 'smd-0402-bodies';
  const terminals = new THREE.InstancedMesh(
    createBeveledSlab(termW, capH, capW, Math.min(0.025, Math.min(termW, capH, capW) * 0.2)),
    tinMat,
    placements.length * 2
  );
  terminals.name = 'smd-0402-terminals';

  const capDummy = new THREE.Object3D();
  const termOffset = (capL - termW) / 2;
  placements.forEach((spot, idx) => {
    capDummy.position.set(spot.x, spot.y, spot.z);
    capDummy.rotation.set(0, spot.rotY, 0);
    capDummy.updateMatrix();
    bodies.setMatrixAt(idx, capDummy.matrix);

    const cos = Math.cos(spot.rotY);
    const sin = Math.sin(spot.rotY);
    capDummy.position.set(spot.x - cos * termOffset, spot.y, spot.z + sin * termOffset);
    capDummy.updateMatrix();
    terminals.setMatrixAt(idx * 2, capDummy.matrix);

    capDummy.position.set(spot.x + cos * termOffset, spot.y, spot.z - sin * termOffset);
    capDummy.updateMatrix();
    terminals.setMatrixAt(idx * 2 + 1, capDummy.matrix);
  });
  bodies.instanceMatrix.needsUpdate = true;
  terminals.instanceMatrix.needsUpdate = true;
  capGroup.add(bodies, terminals);
  root.add(capGroup);

  return root;
}

/**
 * Build the brushed-aluminum cutaway IHS lid (12.5 x 9.0 mm from 02 JSON).
 * Four beveled perimeter beams form an open cutaway viewport exposing the die
 * in cutaway/exploded modes, while 'ihs-cutaway-cap' closes the aperture in
 * closed mode.
 */
export function createCutawayIhsLid(layout, aluMaterial) {
  const lid = new THREE.Group();
  lid.name = 'packageLid';
  const { w, d, wallWidth, frameHeight } = layout.ihs;
  const innerW = w - 2 * wallWidth;
  const innerD = d - 2 * wallWidth;
  lid.userData.dimensionsMm = { w, d, apertureW: innerW, apertureD: innerD };

  const north = new THREE.Mesh(createBeveledSlab(w, frameHeight, wallWidth, 0.04), aluMaterial);
  north.name = 'ihs-frame-north';
  north.position.set(0, 0, -(d - wallWidth) / 2);
  north.castShadow = true;
  north.receiveShadow = true;

  const south = new THREE.Mesh(createBeveledSlab(w, frameHeight, wallWidth, 0.04), aluMaterial);
  south.name = 'ihs-frame-south';
  south.position.set(0, 0, (d - wallWidth) / 2);
  south.castShadow = true;
  south.receiveShadow = true;

  const west = new THREE.Mesh(createBeveledSlab(wallWidth, frameHeight, innerD, 0.04), aluMaterial);
  west.name = 'ihs-frame-west';
  west.position.set(-(w - wallWidth) / 2, 0, 0);
  west.castShadow = true;
  west.receiveShadow = true;

  const east = new THREE.Mesh(createBeveledSlab(wallWidth, frameHeight, innerD, 0.04), aluMaterial);
  east.name = 'ihs-frame-east';
  east.position.set((w - wallWidth) / 2, 0, 0);
  east.castShadow = true;
  east.receiveShadow = true;

  // Solid brushed-aluminum top cap — visible ONLY in 'closed' mode so the
  // default 'cutaway' and 'exploded' modes leave the die physically unobstructed.
  const cap = new THREE.Mesh(createBeveledSlab(innerW + 0.08, frameHeight * 0.9, innerD + 0.08, 0.03), aluMaterial);
  cap.name = 'ihs-cutaway-cap';
  cap.position.set(0, 0.01, 0);
  cap.castShadow = true;
  cap.receiveShadow = true;
  cap.visible = false;

  lid.add(north, south, west, east, cap);
  lid.position.y = PACKAGE_LID_ENDPOINTS[DEFAULT_PACKAGE_VIEW_MODE];
  return lid;
}
