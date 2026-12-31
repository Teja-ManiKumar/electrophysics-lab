import * as THREE from 'three';
import { MAT } from '../materials.js';
import { createBeveledSlab, createMachinedFlange } from '../cadGeometry.js';
import { BOARD_COLS, BOT_ROWS, TOP_ROWS, UNO_HEADER_PINS, holeCoordsMm, isUnoPin } from './schematicSync.js';
import { resistorColorBandsHex } from './resistorBands.mjs';

const MM_TO_WORLD = 0.085; // 84 mm breadboard -> ~7.14 world units wide

export interface BoardComponent3D {
  id: string;
  kind: string;
  label: string;
  pinA: string;
  pinB: string;
  valueOhm?: number;
  color?: string;
  rotationDeg?: number;
}

export interface BoardJumper3D {
  id: string;
  from: string;
  to: string;
  color: string;
}

export function holeToWorld(holeId: string, ySurface = 1.06): THREE.Vector3 {
  const c = holeCoordsMm(holeId);
  const y = isUnoPin(holeId) ? 1.305 : ySurface;
  return new THREE.Vector3(c.x * MM_TO_WORLD, y, c.z * MM_TO_WORLD);
}

/** Build a parametric 30-column solderless breadboard with ABS body, power rail stripes, center trench, and socket matrix. */
export function buildBreadboardBase(): THREE.Group {
  const g = new THREE.Group();
  g.name = 'board-breadboard-base';

  // Matte warm-ceramic ABS breadboard body (avoids harsh flat white blowout)
  const absMat = new THREE.MeshPhysicalMaterial({
    color: 0xd0c9bc,
    roughness: 0.68,
    metalness: 0.04,
    clearcoat: 0.08,
    clearcoatRoughness: 0.62,
  });
  const body = new THREE.Mesh(createBeveledSlab(7.6, 0.32, 4.4, 0.045), absMat);
  body.position.set(0, 0.9, 0);
  body.castShadow = true;
  body.receiveShadow = true;
  body.name = 'breadboard-body';
  g.add(body);

  // Center DIP channel trench
  const trenchMat = new THREE.MeshStandardMaterial({ color: 0xc8c2b2, roughness: 0.75 });
  const trench = new THREE.Mesh(new THREE.BoxGeometry(7.35, 0.05, 0.24), trenchMat);
  trench.position.set(0, 1.055, -0.02);
  g.add(trench);

  // Top & bottom red (+) / blue (-) rail stripes
  const redMat = new THREE.MeshStandardMaterial({ color: 0xdc2626, roughness: 0.5 });
  const blueMat = new THREE.MeshStandardMaterial({ color: 0x2563eb, roughness: 0.5 });
  for (const [zMm, mat] of [
    [-22.9, redMat],
    [-17.1, blueMat],
    [17.1, redMat],
    [22.9, blueMat],
  ] as const) {
    const stripe = new THREE.Mesh(new THREE.BoxGeometry(6.8, 0.015, 0.055), mat);
    stripe.position.set(0, 1.068, zMm * MM_TO_WORLD);
    g.add(stripe);
  }

  // Instanced tie-point socket holes (30 cols x 10 rows = 300 sockets + 100 rail sockets)
  const holeGeo = new THREE.BoxGeometry(0.1, 0.03, 0.1);
  const holeMat = new THREE.MeshStandardMaterial({ color: 0x1a1e26, roughness: 0.9 });
  const totalHoles = BOARD_COLS * (TOP_ROWS.length + BOT_ROWS.length) + 100;
  const inst = new THREE.InstancedMesh(holeGeo, holeMat, totalHoles);
  const m = new THREE.Matrix4();
  let idx = 0;

  for (let col = 1; col <= BOARD_COLS; col++) {
    for (const row of [...TOP_ROWS, ...BOT_ROWS]) {
      const p = holeToWorld(`${row}${col}`, 1.055);
      m.makeTranslation(p.x, p.y, p.z);
      inst.setMatrixAt(idx++, m);
    }
  }
  for (let i = 0; i < 25; i++) {
    const xMm = (i - 12) * 2.54;
    for (const zMm of [-21.5, -18.5, 18.5, 21.5]) {
      m.makeTranslation(xMm * MM_TO_WORLD, 1.055, zMm * MM_TO_WORLD);
      inst.setMatrixAt(idx++, m);
    }
  }
  inst.instanceMatrix.needsUpdate = true;
  inst.name = 'breadboard-sockets';
  g.add(inst);

  // Brass workbench standoffs
  for (const [dx, dz] of [
    [-3.4, -1.9],
    [3.4, -1.9],
    [-3.4, 1.9],
    [3.4, 1.9],
  ]) {
    const leg = new THREE.Mesh(new THREE.CylinderGeometry(0.08, 0.09, 0.74, 12), MAT.matteSteel);
    leg.position.set(dx, 0.37, dz);
    g.add(leg);
  }

  return g;
}

/** Build a parametric 2-layer FR-4 PCB carrier with ENIG pads, solder-mask silkscreen, and vias. */
export function buildPcbBase(): THREE.Group {
  const g = new THREE.Group();
  g.name = 'board-pcb-base';

  const substrate = new THREE.Mesh(createBeveledSlab(7.6, 0.18, 4.4, 0.036), MAT.pcbGreen);
  substrate.position.set(0, 0.95, 0);
  substrate.castShadow = true;
  substrate.receiveShadow = true;
  substrate.name = 'pcb-fr4-substrate';
  g.add(substrate);

  // Beveled ENIG copper ground pour outline on top edge
  const ring = new THREE.Mesh(createBeveledSlab(7.32, 0.018, 4.12, 0.006), MAT.enigGold);
  ring.position.set(0, 1.045, 0);
  g.add(ring);

  const maskInner = new THREE.Mesh(createBeveledSlab(7.12, 0.022, 3.92, 0.006), MAT.pcbGreen);
  maskInner.position.set(0, 1.048, 0);
  g.add(maskInner);

  // Gold-plated corner mounting rings (createMachinedFlange) + standoffs
  for (const [dx, dz] of [
    [-3.45, -1.85],
    [3.45, -1.85],
    [-3.45, 1.85],
    [3.45, 1.85],
  ]) {
    const pad = createMachinedFlange(0.2, 0.09, 0.03, 6);
    pad.position.set(dx, 1.055, dz);
    pad.traverse((o) => {
      const m = o as THREE.Mesh;
      if (!m.isMesh) return;
      m.material = m.name === 'socket-head fasteners' ? MAT.stainless : MAT.enigGold;
      m.castShadow = false;
    });
    g.add(pad);
    const leg = new THREE.Mesh(new THREE.CylinderGeometry(0.08, 0.09, 0.86, 12), MAT.matteSteel);
    leg.position.set(dx, 0.43, dz);
    g.add(leg);
  }

  return g;
}

/** Build parametric 3D component meshes (resistor, LED, capacitor, button) spanning pinA -> pinB. */
export function buildComponentMesh(
  comp: BoardComponent3D,
  pcbMode: boolean,
  lit: boolean,
): THREE.Group {
  const g = new THREE.Group();
  g.name = `board-comp-${comp.id}`;
  const yBase = pcbMode ? 1.06 : 1.07;
  const pA = holeToWorld(comp.pinA, yBase);
  const pB = holeToWorld(comp.pinB, yBase);
  const mid = pA.clone().add(pB).multiplyScalar(0.5);
  const dir = pB.clone().sub(pA);
  const dist = Math.max(0.28, dir.length());
  const yaw = Math.atan2(dir.x, dir.z);

  // Two bright stainless metallic leads + PCB ENIG pads
  const leadGeo = new THREE.CylinderGeometry(0.025, 0.025, 0.28, 10);
  for (const pt of [pA, pB]) {
    const lead = new THREE.Mesh(leadGeo, MAT.stainless);
    lead.position.set(pt.x, yBase + 0.12, pt.z);
    g.add(lead);
    if (pcbMode) {
      const pad = new THREE.Mesh(new THREE.CylinderGeometry(0.085, 0.085, 0.02, 12), MAT.enigGold);
      pad.position.set(pt.x, yBase + 0.005, pt.z);
      g.add(pad);
    }
  }

  const bodyHolder = new THREE.Group();
  bodyHolder.position.set(mid.x, yBase + 0.26, mid.z);
  bodyHolder.rotation.y = yaw;

  if (comp.kind === 'resistor') {
    // v7-pbr-resistor-caps: contoured ceramic dogbone body + horizontal lead shoulders + EIA 4-band rings
    const tanMat = new THREE.MeshStandardMaterial({ color: 0xd9b382, roughness: 0.42, metalness: 0.04 });
    const bodyLen = Math.min(0.54, Math.max(0.32, dist * 0.62));
    const core = new THREE.Mesh(new THREE.CylinderGeometry(0.072, 0.072, bodyLen, 16), tanMat);
    core.rotation.x = Math.PI / 2;
    core.castShadow = true;
    bodyHolder.add(core);
    for (const endSide of [-1, 1]) {
      const cap = new THREE.Mesh(new THREE.CylinderGeometry(0.092, 0.088, 0.09, 16), tanMat);
      cap.rotation.x = Math.PI / 2;
      cap.position.z = endSide * (bodyLen * 0.5 - 0.02);
      cap.castShadow = true;
      bodyHolder.add(cap);
    }
    // Horizontal axial wire bridging both vertical pin leads
    const axialWire = new THREE.Mesh(new THREE.CylinderGeometry(0.024, 0.024, dist, 10), MAT.stainless);
    axialWire.rotation.x = Math.PI / 2;
    bodyHolder.add(axialWire);

    const bands = resistorColorBandsHex(comp.valueOhm ?? 1000);
    bands.forEach((col, i) => {
      const band = new THREE.Mesh(
        new THREE.CylinderGeometry(0.077, 0.077, 0.032, 16),
        new THREE.MeshStandardMaterial({
          color: col,
          roughness: i === 3 ? 0.25 : 0.38,
          metalness: i === 3 ? 0.65 : 0.08,
        }),
      );
      band.rotation.x = Math.PI / 2;
      band.position.z = -bodyLen * 0.32 + i * (bodyLen * 0.21);
      bodyHolder.add(band);
    });
  } else if (comp.kind === 'led') {
    const ledColor = new THREE.Color(comp.color ?? '#22c55e');
    const lensMat = new THREE.MeshStandardMaterial({
      color: ledColor,
      emissive: ledColor,
      emissiveIntensity: lit ? 2.2 : 0.14,
      roughness: 0.1,
      metalness: 0.04,
      transparent: true,
      opacity: 0.86,
    });
    // Bottom flange lip
    const rim = new THREE.Mesh(new THREE.CylinderGeometry(0.165, 0.165, 0.045, 20), lensMat);
    rim.position.y = -0.02;
    bodyHolder.add(rim);
    // Cylindrical body & hemispherical lens dome
    const cyl = new THREE.Mesh(new THREE.CylinderGeometry(0.14, 0.14, 0.24, 20), lensMat);
    cyl.position.y = 0.1;
    bodyHolder.add(cyl);
    const cap = new THREE.Mesh(new THREE.SphereGeometry(0.14, 20, 14), lensMat);
    cap.position.y = 0.22;
    bodyHolder.add(cap);
    // Internal metallic reflector cup & glowing die core
    const anvil = new THREE.Mesh(new THREE.BoxGeometry(0.06, 0.12, 0.03), MAT.stainless);
    anvil.position.y = 0.08;
    const die = new THREE.Mesh(
      new THREE.SphereGeometry(0.045, 12, 10),
      new THREE.MeshStandardMaterial({
        color: 0xffffff,
        emissive: ledColor,
        emissiveIntensity: lit ? 4.2 : 0.2,
      }),
    );
    die.position.y = 0.16;
    bodyHolder.add(anvil, die);
  } else if (comp.kind === 'capacitor') {
    const capMat = new THREE.MeshStandardMaterial({ color: 0x1d4ed8, roughness: 0.3, metalness: 0.18 });
    const cyl = new THREE.Mesh(new THREE.CylinderGeometry(0.135, 0.135, 0.34, 20), capMat);
    cyl.position.y = 0.11;
    cyl.castShadow = true;
    const topVent = new THREE.Mesh(
      new THREE.CylinderGeometry(0.122, 0.122, 0.02, 20),
      new THREE.MeshStandardMaterial({ color: 0xdbe4ee, roughness: 0.22, metalness: 0.88 }),
    );
    topVent.position.y = 0.285;
    const stripe = new THREE.Mesh(
      new THREE.BoxGeometry(0.045, 0.32, 0.02),
      new THREE.MeshStandardMaterial({ color: 0xe2e8f0, roughness: 0.45 }),
    );
    stripe.position.set(0, 0.11, 0.132);
    bodyHolder.add(cyl, topVent, stripe);
  } else if (comp.kind === 'diode' || comp.kind === 'zener') {
    const isZener = comp.kind === 'zener';
    const body = new THREE.Mesh(
      new THREE.CylinderGeometry(0.068, 0.068, 0.36, 14),
      new THREE.MeshStandardMaterial({ color: isZener ? 0x1e293b : 0xd97706, roughness: 0.25, metalness: 0.1 })
    );
    body.rotation.x = Math.PI / 2;
    const band = new THREE.Mesh(
      new THREE.CylinderGeometry(0.072, 0.072, 0.06, 14),
      new THREE.MeshStandardMaterial({ color: isZener ? 0xe2e8f0 : 0x111827, roughness: 0.3 })
    );
    band.rotation.x = Math.PI / 2;
    band.position.z = 0.11;
    bodyHolder.add(body, band);
  } else if (comp.kind === 'bjt_npn' || comp.kind === 'bjt_pnp') {
    // Authentic TO-92 D-shaped plastic package + 3rd center lead
    const to92 = new THREE.Mesh(
      new THREE.CylinderGeometry(0.14, 0.14, 0.26, 14, 1, false, 0, Math.PI * 1.45),
      new THREE.MeshStandardMaterial({ color: 0x111827, roughness: 0.45 })
    );
    to92.position.y = 0.08;
    const centerLead = new THREE.Mesh(new THREE.CylinderGeometry(0.022, 0.022, 0.28, 8), MAT.matteSteel);
    centerLead.position.set(0, -0.14, 0);
    bodyHolder.add(to92, centerLead);
  } else if (comp.kind === 'opamp' || comp.kind === 'timer555') {
    // DIP-8 IC body with pin-1 semicircular notch + 8 metallic legs
    const ic = new THREE.Mesh(
      new THREE.BoxGeometry(0.36, 0.16, 0.56),
      new THREE.MeshStandardMaterial({ color: 0x0f172a, roughness: 0.42 })
    );
    ic.position.y = 0.02;
    const notch = new THREE.Mesh(
      new THREE.CylinderGeometry(0.05, 0.05, 0.17, 10),
      new THREE.MeshStandardMaterial({ color: 0x334155 })
    );
    notch.position.set(0, 0.02, -0.27);
    bodyHolder.add(ic, notch);
    for (let i = 0; i < 4; i++) {
      for (const sx of [-0.19, 0.19]) {
        const leg = new THREE.Mesh(new THREE.BoxGeometry(0.03, 0.22, 0.04), MAT.matteSteel);
        leg.position.set(sx, -0.10, -0.20 + i * 0.133);
        bodyHolder.add(leg);
      }
    }
  } else if (comp.kind === 'reg_7805') {
    // TO-220 voltage regulator with brushed aluminum heatsink tab
    const plastic = new THREE.Mesh(new THREE.BoxGeometry(0.42, 0.34, 0.18), new THREE.MeshStandardMaterial({ color: 0x111827, roughness: 0.45 }));
    plastic.position.y = 0.12;
    const tab = new THREE.Mesh(new THREE.BoxGeometry(0.42, 0.28, 0.05), MAT.matteSteel);
    tab.position.set(0, 0.38, -0.06);
    bodyHolder.add(plastic, tab);
  } else if (comp.kind === 'potentiometer') {
    const base = new THREE.Mesh(new THREE.BoxGeometry(0.38, 0.20, 0.38), new THREE.MeshStandardMaterial({ color: 0x1d4ed8, roughness: 0.4 }));
    const knob = new THREE.Mesh(new THREE.CylinderGeometry(0.12, 0.12, 0.24, 16), new THREE.MeshStandardMaterial({ color: 0xe2e8f0, roughness: 0.35 }));
    knob.position.y = 0.20;
    bodyHolder.add(base, knob);
  } else if (comp.kind === 'seven_seg') {
    const housing = new THREE.Mesh(new THREE.BoxGeometry(0.54, 0.22, 0.76), new THREE.MeshStandardMaterial({ color: 0x1e293b, roughness: 0.4 }));
    const face = new THREE.Mesh(new THREE.BoxGeometry(0.44, 0.02, 0.64), new THREE.MeshStandardMaterial({ color: 0x090d16, emissive: lit ? 0xef4444 : 0x3f1010, emissiveIntensity: lit ? 1.2 : 0.25 }));
    face.position.y = 0.115;
    bodyHolder.add(housing, face);
  } else if (comp.kind === 'oled_i2c') {
    const pcb = new THREE.Mesh(new THREE.BoxGeometry(0.95, 0.06, 0.68), new THREE.MeshStandardMaterial({ color: 0x1d4ed8, roughness: 0.4 }));
    const screen = new THREE.Mesh(new THREE.BoxGeometry(0.84, 0.05, 0.48), new THREE.MeshStandardMaterial({ color: 0x020617, emissive: 0x0ea5e9, emissiveIntensity: 0.35, roughness: 0.12 }));
    screen.position.y = 0.05;
    bodyHolder.add(pcb, screen);
  } else {
    // Tactile push button with metallic collar
    const housing = new THREE.Mesh(new THREE.BoxGeometry(0.32, 0.16, 0.32), MAT.pcbBlack);
    housing.castShadow = true;
    const collar = new THREE.Mesh(new THREE.BoxGeometry(0.28, 0.03, 0.28), MAT.matteSteel);
    collar.position.y = 0.085;
    const plunger = new THREE.Mesh(
      new THREE.CylinderGeometry(0.09, 0.09, 0.12, 16),
      new THREE.MeshStandardMaterial({ color: 0xef4444, roughness: 0.35 }),
    );
    plunger.position.y = 0.14;
    bodyHolder.add(housing, collar, plunger);
  }

  g.add(bodyHolder);
  return g;
}

/** Build either an arched insulated jumper wire (breadboard) or flat copper trace (2-layer PCB). */
export function buildJumperOrTraceMesh(jumper: BoardJumper3D, pcbMode: boolean): THREE.Object3D {
  const yBase = 1.07;
  const pA = holeToWorld(jumper.from, yBase);
  const pB = holeToWorld(jumper.to, yBase);

  if (pcbMode && !isUnoPin(jumper.from) && !isUnoPin(jumper.to)) {
    const corner = new THREE.Vector3(pB.x, yBase + 0.015, pA.z);
    const curve = new THREE.CatmullRomCurve3([
      pA.clone().setY(yBase + 0.015),
      corner,
      pB.clone().setY(yBase + 0.015),
    ]);
    const geo = new THREE.TubeGeometry(curve, 16, 0.032, 6, false);
    const mesh = new THREE.Mesh(geo, MAT.copper);
    mesh.name = `pcb-trace-${jumper.id}`;
    return mesh;
  }

  const g = new THREE.Group();
  g.name = `board-jumper-${jumper.id}`;

  const ferruleH = 0.15;
  const start = pA.clone().add(new THREE.Vector3(0, ferruleH, 0));
  const end = pB.clone().add(new THREE.Vector3(0, ferruleH, 0));
  const span = start.distanceTo(end);
  const archH = Math.min(1.18, 0.34 + span * 0.2);
  const p1 = start.clone().add(new THREE.Vector3(0, Math.min(0.32, archH * 0.55), 0));
  const mid = start.clone().add(end).multiplyScalar(0.5);
  mid.y = Math.max(start.y, end.y) + archH;
  const p3 = end.clone().add(new THREE.Vector3(0, Math.min(0.32, archH * 0.55), 0));

  // Smooth parabolic Catmull-Rom jumper exiting vertically from DuPont ferrules (zero kinks)
  const curve = new THREE.CatmullRomCurve3([start, p1, mid, p3, end], false, 'centripetal', 0.5);
  const wireMesh = new THREE.Mesh(
    new THREE.TubeGeometry(curve, 36, 0.028, 10, false),
    new THREE.MeshPhysicalMaterial({
      color: new THREE.Color(jumper.color || '#38bdf8'),
      roughness: 0.34,
      metalness: 0.08,
      clearcoat: 0.22,
      clearcoatRoughness: 0.32,
    }),
  );
  wireMesh.castShadow = true;
  g.add(wireMesh);

  // Tapered dark DuPont crimp housings + metallic strain collar & bright stainless pin tips
  const housingMat = new THREE.MeshStandardMaterial({ color: 0x181c24, roughness: 0.52, metalness: 0.16 });
  const housingGeo = createBeveledSlab(0.088, ferruleH, 0.088, 0.012);
  const collarGeo = new THREE.CylinderGeometry(0.038, 0.038, 0.028, 12);
  const pinTipGeo = new THREE.CylinderGeometry(0.018, 0.018, 0.09, 8);
  for (const pt of [pA, pB]) {
    const boot = new THREE.Mesh(housingGeo, housingMat);
    boot.position.set(pt.x, pt.y + ferruleH * 0.5, pt.z);
    const collar = new THREE.Mesh(collarGeo, MAT.brushedGold);
    collar.position.set(pt.x, pt.y + ferruleH + 0.008, pt.z);
    const tip = new THREE.Mesh(pinTipGeo, MAT.stainless);
    tip.position.set(pt.x, pt.y + 0.02, pt.z);
    g.add(boot, collar, tip);
  }
  return g;
}

/** Build a crisp procedural silkscreen CanvasTexture for 3D PCB/IC assets. */
function makeSilkscreenTexture(lines: string[], bgHex: string, fgHex = '#f8fafc'): THREE.CanvasTexture | null {
  if (typeof document === 'undefined') return null;
  const canvas = document.createElement('canvas');
  canvas.width = 512;
  canvas.height = 256;
  const ctx = canvas.getContext('2d');
  if (!ctx) return null;
  ctx.fillStyle = bgHex;
  ctx.fillRect(0, 0, canvas.width, canvas.height);
  ctx.strokeStyle = 'rgba(248,250,252,0.45)';
  ctx.lineWidth = 4;
  ctx.strokeRect(10, 10, canvas.width - 20, canvas.height - 20);
  ctx.fillStyle = fgHex;
  ctx.textAlign = 'left';
  ctx.textBaseline = 'middle';
  lines.forEach((line, i) => {
    ctx.font = i === 0 ? 'bold 34px monospace' : '24px monospace';
    ctx.fillText(line, 28, 62 + i * 56);
  });
  const tex = new THREE.CanvasTexture(canvas);
  tex.anisotropy = 4;
  tex.needsUpdate = true;
  return tex;
}

/**
 * Priority 3 (v6.1) — Detailed 3D Arduino Uno R3 (ATmega328P) MCU Dock
 * mounted cleanly behind the solderless breadboard in Board Lab.
 */
export function buildArduinoUnoDock(): THREE.Group {
  const g = new THREE.Group();
  g.name = 'board-arduino-uno-dock';
  g.position.set(0, 0, -3.55);

  const unoBlueMat = new THREE.MeshPhysicalMaterial({
    color: 0x09382e,
    roughness: 0.44,
    metalness: 0.14,
    clearcoat: 0.42,
    clearcoatRoughness: 0.28,
  });
  const pcb = new THREE.Mesh(createBeveledSlab(4.4, 0.12, 2.35, 0.025), unoBlueMat);
  pcb.position.set(0, 0.92, 0);
  pcb.castShadow = true;
  pcb.receiveShadow = true;
  pcb.name = 'arduino-uno-pcb';
  g.add(pcb);

  // Brass standoffs
  for (const [dx, dz] of [[-1.95, -0.95], [1.95, -0.95], [-1.95, 0.95], [1.95, 0.95]]) {
    const leg = new THREE.Mesh(new THREE.CylinderGeometry(0.07, 0.08, 0.86, 12), MAT.matteSteel);
    leg.position.set(dx, 0.43, dz);
    g.add(leg);
  }

  // Crisp silkscreen decal on the board surface
  const silkTex = makeSilkscreenTexture(
    ['ARDUINO UNO R3', 'ATmega328P · 16 MHz', 'D0..D13   A0..A5   5V/GND'],
    '#09382e',
    '#d9f2ec',
  );
  if (silkTex) {
    const silk = new THREE.Mesh(
      new THREE.PlaneGeometry(2.6, 1.05),
      new THREE.MeshStandardMaterial({ map: silkTex, roughness: 0.45, metalness: 0.05 }),
    );
    silk.rotation.x = -Math.PI / 2;
    silk.position.set(-0.2, 0.985, -0.15);
    g.add(silk);
  }

  // Beveled USB-B metallic shielding housing + rim collar (left rear)
  const usb = new THREE.Mesh(createBeveledSlab(0.75, 0.46, 0.56, 0.03), MAT.stainless);
  usb.position.set(-2.05, 1.21, -0.45);
  usb.castShadow = true;
  const usbRim = new THREE.Mesh(createBeveledSlab(0.06, 0.5, 0.6, 0.015), MAT.aluHeatSpreader);
  usbRim.position.set(-2.4, 1.21, -0.45);
  g.add(usb, usbRim);

  // Beveled DC Barrel power jack (left front)
  const barrel = new THREE.Mesh(
    createBeveledSlab(0.68, 0.42, 0.44, 0.028),
    new THREE.MeshStandardMaterial({ color: 0x181c22, roughness: 0.65 }),
  );
  barrel.position.set(-2.05, 1.19, 0.65);
  barrel.castShadow = true;
  g.add(barrel);

  // Socketed beveled ATmega328P DIP-28 MCU with 28 silver pins
  const mcuBody = new THREE.Mesh(
    createBeveledSlab(1.75, 0.22, 0.48, 0.028),
    new THREE.MeshStandardMaterial({ color: 0x1b2028, roughness: 0.55, metalness: 0.1 }),
  );
  mcuBody.position.set(0.55, 1.09, 0.35);
  mcuBody.castShadow = true;
  mcuBody.name = 'arduino-atmega328p-dip28';
  g.add(mcuBody);

  const pinGeo = new THREE.BoxGeometry(0.035, 0.16, 0.035);
  for (let i = 0; i < 14; i++) {
    const px = -0.22 + i * 0.118;
    for (const pz of [0.09, 0.61]) {
      const pin = new THREE.Mesh(pinGeo, MAT.matteSteel);
      pin.position.set(px, 1.02, pz);
      g.add(pin);
    }
  }

  // Dual black female pin-header strips (Digital top, Power + Analog bottom)
  const hdrMat = new THREE.MeshStandardMaterial({ color: 0x11151b, roughness: 0.6 });
  for (const [hx, hz, hw] of [
    [0.45, -1.02, 2.75],
    [0.55, 1.02, 2.45],
  ] as const) {
    const hdr = new THREE.Mesh(new THREE.BoxGeometry(hw, 0.32, 0.16), hdrMat);
    hdr.position.set(hx, 1.14, hz);
    hdr.castShadow = true;
    g.add(hdr);
  }

  // Visible female socket openings on top of both Arduino Uno headers (24 interactive pins)
  const sockGeo = new THREE.BoxGeometry(0.075, 0.02, 0.075);
  const sockMat = new THREE.MeshStandardMaterial({ color: 0xd4af37, roughness: 0.4, metalness: 0.65 });
  for (const pin of UNO_HEADER_PINS) {
    const s = new THREE.Mesh(sockGeo, sockMat);
    // Convert BayBoard local coordinates into arduinoDock local space (z offset -3.55)
    s.position.set(pin.xMm * MM_TO_WORLD, 1.302, pin.zMm * MM_TO_WORLD + 3.55);
    s.name = `uno-pin-${pin.id}`;
    g.add(s);
  }

  // 16 MHz crystal can & tactile reset button
  const xtal = new THREE.Mesh(
    new THREE.BoxGeometry(0.32, 0.12, 0.16),
    new THREE.MeshStandardMaterial({ color: 0xdbe4ee, metalness: 0.9, roughness: 0.18 }),
  );
  xtal.position.set(-0.75, 1.04, 0.45);
  g.add(xtal);

  const resetBase = new THREE.Mesh(new THREE.BoxGeometry(0.24, 0.1, 0.24), MAT.matteSteel);
  resetBase.position.set(-1.35, 1.03, -0.82);
  const resetCap = new THREE.Mesh(
    new THREE.CylinderGeometry(0.07, 0.07, 0.12, 12),
    new THREE.MeshStandardMaterial({ color: 0xef4444, roughness: 0.4 }),
  );
  resetCap.position.set(-1.35, 1.1, -0.82);
  g.add(resetBase, resetCap);

  // Power ON (green) and PB5/L (amber) SMD indicator LEDs
  const onLed = new THREE.Mesh(
    new THREE.BoxGeometry(0.11, 0.06, 0.07),
    new THREE.MeshStandardMaterial({ color: 0x22c55e, emissive: 0x22c55e, emissiveIntensity: 2.0 }),
  );
  onLed.position.set(1.65, 1.01, -0.58);
  const pb5Led = new THREE.Mesh(
    new THREE.BoxGeometry(0.11, 0.06, 0.07),
    new THREE.MeshStandardMaterial({ color: 0xf59e0b, emissive: 0xf59e0b, emissiveIntensity: 1.4 }),
  );
  pb5Led.position.set(1.35, 1.01, -0.58);
  pb5Led.name = 'arduino-pb5-led';
  g.add(onLed, pb5Led);

  // TX & RX amber SMD LEDs next to ON/L
  for (const [lx, lz, nm] of [[1.05, -0.58, 'arduino-tx-led'], [0.82, -0.58, 'arduino-rx-led']] as const) {
    const smd = new THREE.Mesh(
      new THREE.BoxGeometry(0.09, 0.05, 0.06),
      new THREE.MeshStandardMaterial({ color: 0xf59e0b, emissive: 0xf59e0b, emissiveIntensity: 0.35 }),
    );
    smd.position.set(lx, 1.005, lz);
    smd.name = nm;
    g.add(smd);
  }

  // Recessed USB-B dark cavity + white inner tongue + DC barrel socket bore
  const usbCavity = new THREE.Mesh(
    new THREE.BoxGeometry(0.06, 0.3, 0.38),
    new THREE.MeshStandardMaterial({ color: 0x0b0f16, roughness: 0.8 }),
  );
  usbCavity.position.set(-2.41, 1.21, -0.45);
  const usbTongue = new THREE.Mesh(
    new THREE.BoxGeometry(0.07, 0.14, 0.16),
    new THREE.MeshStandardMaterial({ color: 0xe2e8f0, roughness: 0.4 }),
  );
  usbTongue.position.set(-2.39, 1.21, -0.45);
  const barrelBore = new THREE.Mesh(
    new THREE.CylinderGeometry(0.11, 0.11, 0.06, 14),
    new THREE.MeshStandardMaterial({ color: 0x090c12, roughness: 0.85 }),
  );
  barrelBore.rotation.z = Math.PI / 2;
  barrelBore.position.set(-2.38, 1.19, 0.65);
  g.add(usbCavity, usbTongue, barrelBore);

  // 4 machined gold-plated mounting hole flanges with dark drill centers
  const mntHoleGeo = new THREE.CylinderGeometry(0.07, 0.07, 0.036, 14);
  const holeDarkMat = new THREE.MeshStandardMaterial({ color: 0x090d14, roughness: 0.9 });
  for (const [mx, mz] of [[-1.95, -0.95], [1.95, -0.95], [-1.95, 0.95], [1.95, 0.95]]) {
    const r = createMachinedFlange(0.15, 0.075, 0.024, 6);
    r.position.set(mx, 0.985, mz);
    r.traverse((o) => {
      const m = o as THREE.Mesh;
      if (!m.isMesh) return;
      m.material = m.name === 'socket-head fasteners' ? MAT.stainless : MAT.enigGold;
      m.castShadow = false;
    });
    const h = new THREE.Mesh(mntHoleGeo, holeDarkMat);
    h.position.set(mx, 0.986, mz);
    g.add(r, h);
  }

  // 2x3 Gold ICSP programming header on right edge
  const icspPinGeo = new THREE.CylinderGeometry(0.018, 0.018, 0.2, 8);
  for (let row = 0; row < 3; row++) {
    for (let col = 0; col < 2; col++) {
      const pin = new THREE.Mesh(icspPinGeo, MAT.enigGold);
      pin.position.set(1.88 + col * 0.12, 1.07, -0.12 + row * 0.12);
      g.add(pin);
    }
  }

  // Pin-1 notch & laser-etched ATMEGA328P-PU silkscreen on DIP-28 MCU
  const dipNotch = new THREE.Mesh(
    new THREE.CylinderGeometry(0.065, 0.065, 0.02, 12),
    new THREE.MeshStandardMaterial({ color: 0x0b0f16, roughness: 0.7 }),
  );
  dipNotch.position.set(-0.28, 1.202, 0.35);
  g.add(dipNotch);

  const dipTex = makeSilkscreenTexture(['ATMEGA328P-PU', 'AVR 16MHz · EP-V7'], '#181d25', '#cbd5e1');
  if (dipTex) {
    const dipLabel = new THREE.Mesh(
      new THREE.PlaneGeometry(1.42, 0.34),
      new THREE.MeshStandardMaterial({ map: dipTex, roughness: 0.5, metalness: 0.08 }),
    );
    dipLabel.rotation.x = -Math.PI / 2;
    dipLabel.position.set(0.58, 1.203, 0.35);
    g.add(dipLabel);
  }

  return g;
}
