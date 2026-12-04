import * as THREE from 'three';
import { MAT } from '../materials.js';
import { BOARD_COLS, BOT_ROWS, TOP_ROWS, holeCoordsMm } from './schematicSync.js';

const MM_TO_WORLD = 0.085; // 84 mm breadboard -> ~7.14 world units wide

export interface BoardComponent3D {
  id: string;
  kind: string;
  label: string;
  pinA: string;
  pinB: string;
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
  return new THREE.Vector3(c.x * MM_TO_WORLD, ySurface, c.z * MM_TO_WORLD);
}

/** Build a parametric 30-column solderless breadboard with ABS body, power rail stripes, center trench, and socket matrix. */
export function buildBreadboardBase(): THREE.Group {
  const g = new THREE.Group();
  g.name = 'board-breadboard-base';

  // Cream ABS breadboard body
  const absMat = new THREE.MeshStandardMaterial({
    color: 0xe8e4d8,
    roughness: 0.55,
    metalness: 0.05,
  });
  const body = new THREE.Mesh(new THREE.BoxGeometry(7.6, 0.32, 4.4), absMat);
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

  const substrate = new THREE.Mesh(new THREE.BoxGeometry(7.6, 0.18, 4.4), MAT.pcbGreen);
  substrate.position.set(0, 0.95, 0);
  substrate.castShadow = true;
  substrate.receiveShadow = true;
  substrate.name = 'pcb-fr4-substrate';
  g.add(substrate);

  // Copper ground pour plane outline on bottom/top edge
  const ring = new THREE.Mesh(new THREE.BoxGeometry(7.35, 0.018, 4.15), MAT.enigGold);
  ring.position.set(0, 1.045, 0);
  g.add(ring);

  const maskInner = new THREE.Mesh(new THREE.BoxGeometry(7.15, 0.022, 3.95), MAT.pcbGreen);
  maskInner.position.set(0, 1.048, 0);
  g.add(maskInner);

  // Mounting holes with ENIG annular rings
  for (const [dx, dz] of [
    [-3.45, -1.85],
    [3.45, -1.85],
    [-3.45, 1.85],
    [3.45, 1.85],
  ]) {
    const pad = new THREE.Mesh(new THREE.CylinderGeometry(0.16, 0.16, 0.2, 16), MAT.enigGold);
    pad.position.set(dx, 0.96, dz);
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

  // Two metal leads + PCB ENIG pads
  const leadGeo = new THREE.CylinderGeometry(0.025, 0.025, 0.28, 8);
  for (const pt of [pA, pB]) {
    const lead = new THREE.Mesh(leadGeo, MAT.matteSteel);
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
    const tanMat = new THREE.MeshStandardMaterial({ color: 0xd6b07c, roughness: 0.45 });
    const body = new THREE.Mesh(new THREE.CylinderGeometry(0.085, 0.085, Math.min(0.62, dist * 0.7), 12), tanMat);
    body.rotation.x = Math.PI / 2;
    bodyHolder.add(body);
    // Color bands
    const bands = [0x8b4513, 0x111827, 0xdc2626, 0xd4af37];
    bands.forEach((col, i) => {
      const band = new THREE.Mesh(
        new THREE.CylinderGeometry(0.089, 0.089, 0.035, 12),
        new THREE.MeshStandardMaterial({ color: col, roughness: 0.4 }),
      );
      band.rotation.x = Math.PI / 2;
      band.position.z = -0.15 + i * 0.1;
      bodyHolder.add(band);
    });
  } else if (comp.kind === 'led') {
    const ledColor = new THREE.Color(comp.color ?? '#22c55e');
    const domeMat = new THREE.MeshStandardMaterial({
      color: ledColor,
      emissive: ledColor,
      emissiveIntensity: lit ? 2.4 : 0.15,
      roughness: 0.18,
      metalness: 0.05,
    });
    const cyl = new THREE.Mesh(new THREE.CylinderGeometry(0.14, 0.14, 0.24, 16), domeMat);
    cyl.position.y = 0.08;
    bodyHolder.add(cyl);
    const cap = new THREE.Mesh(new THREE.SphereGeometry(0.14, 16, 12), domeMat);
    cap.position.y = 0.2;
    bodyHolder.add(cap);
  } else if (comp.kind === 'capacitor') {
    const capMat = new THREE.MeshStandardMaterial({ color: 0x1d4ed8, roughness: 0.35, metalness: 0.2 });
    const cyl = new THREE.Mesh(new THREE.CylinderGeometry(0.13, 0.13, 0.32, 16), capMat);
    cyl.position.y = 0.1;
    bodyHolder.add(cyl);
  } else {
    // Tactile push button
    const housing = new THREE.Mesh(new THREE.BoxGeometry(0.32, 0.16, 0.32), MAT.pcbBlack);
    bodyHolder.add(housing);
    const plunger = new THREE.Mesh(
      new THREE.CylinderGeometry(0.09, 0.09, 0.12, 12),
      new THREE.MeshStandardMaterial({ color: 0xef4444, roughness: 0.4 }),
    );
    plunger.position.y = 0.12;
    bodyHolder.add(plunger);
  }

  g.add(bodyHolder);
  return g;
}

/** Build either an arched insulated jumper wire (breadboard) or flat copper trace (2-layer PCB). */
export function buildJumperOrTraceMesh(jumper: BoardJumper3D, pcbMode: boolean): THREE.Mesh {
  const yBase = pcbMode ? 1.07 : 1.07;
  const pA = holeToWorld(jumper.from, yBase);
  const pB = holeToWorld(jumper.to, yBase);

  if (pcbMode) {
    // Flat copper trace along Manhattan path on the top copper layer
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

  const mid = pA.clone().add(pB).multiplyScalar(0.5);
  mid.y = yBase + 0.52;
  const curve = new THREE.QuadraticBezierCurve3(pA, mid, pB);
  const geo = new THREE.TubeGeometry(curve, 16, 0.032, 8, false);
  const mat = new THREE.MeshStandardMaterial({
    color: new THREE.Color(jumper.color || '#38bdf8'),
    roughness: 0.42,
    metalness: 0.1,
  });
  const mesh = new THREE.Mesh(geo, mat);
  mesh.name = `board-jumper-${jumper.id}`;
  return mesh;
}
