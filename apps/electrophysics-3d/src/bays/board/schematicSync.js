// @ts-check
/**
 * WP-10.1 — Canonical Breadboard / 2D Schematic / 3D PCB netlist & tie-strip engine.
 * Import-free so Node 20 tests and the browser workbench execute identical logic.
 *
 * Breadboard geometry (standard 30-column half-size tie-strip layout):
 * - Power rails: `top+`, `top-`, `bot+`, `bot-` (each continuous across columns 1..30)
 * - Upper terminal strips: rows A..E, columns 1..30 (`A1`..`E30`), each column tied internally (`col_top_<c>`)
 * - Lower terminal strips: rows F..J, columns 1..30 (`F1`..`J30`), each column tied internally (`col_bot_<c>`)
 */

export const BOARD_COLS = 30;
export const TOP_ROWS = ['A', 'B', 'C', 'D', 'E'];
export const BOT_ROWS = ['F', 'G', 'H', 'I', 'J'];
export const RAIL_IDS = ['top+', 'top-', 'bot+', 'bot-'];

// Canonical 3D Arduino Uno R3 female header pins (coordinates in mm matching MM_TO_WORLD = 0.085)
const UNO_DIGITAL_NAMES = [
  'UNO_D13', 'UNO_D12', 'UNO_D11', 'UNO_D10', 'UNO_D9', 'UNO_D8',
  'UNO_D7', 'UNO_D6', 'UNO_D5', 'UNO_D4', 'UNO_D3', 'UNO_D2', 'UNO_D1', 'UNO_D0',
];
const UNO_POWER_ANALOG_NAMES = [
  'UNO_3V3', 'UNO_5V', 'UNO_GND', 'UNO_VIN',
  'UNO_A0', 'UNO_A1', 'UNO_A2', 'UNO_A3', 'UNO_A4', 'UNO_A5',
];

export const UNO_HEADER_PINS = Object.freeze([
  ...UNO_DIGITAL_NAMES.map((id, i) => ({
    id,
    bank: 'digital',
    xMm: (-0.79 + (i * 2.48) / 13) / 0.085,
    zMm: -4.57 / 0.085,
  })),
  ...UNO_POWER_ANALOG_NAMES.map((id, i) => ({
    id,
    bank: i < 4 ? 'power' : 'analog',
    xMm: (-0.53 + (i * 2.16) / 9) / 0.085,
    zMm: -2.53 / 0.085,
  })),
]);

const UNO_PIN_BY_ID = new Map(UNO_HEADER_PINS.map((p) => [p.id, p]));
/** @param {unknown} holeId @returns {boolean} */
export function isUnoPin(holeId) {
  return typeof holeId === 'string' && UNO_PIN_BY_ID.has(holeId.trim().toUpperCase());
}

export const JUMPER_COLORS = [
  { id: 'red', hex: '#ef4444', label: 'Red (VDD)' },
  { id: 'black', hex: '#1e293b', label: 'Black (GND)' },
  { id: 'amber', hex: '#f59e0b', label: 'Amber' },
  { id: 'blue', hex: '#38bdf8', label: 'Blue' },
  { id: 'green', hex: '#22c55e', label: 'Green' },
  { id: 'violet', hex: '#a78bfa', label: 'Violet' },
];

export const DEFAULT_BOARD_STATE = {
  viewMode: 'breadboard', // 'breadboard' | 'schematic' | 'pcb'
  supplyV: 5.0,
  components: [
    {
      id: 'r1',
      kind: 'resistor',
      label: 'R1',
      valueOhm: 1000,
      pinA: 'top+',
      pinB: 'E10',
      rotationDeg: 0,
    },
    {
      id: 'r2',
      kind: 'resistor',
      label: 'R2',
      valueOhm: 1000,
      pinA: 'C10',
      pinB: 'top-',
      rotationDeg: 90,
    },
    {
      id: 'led1',
      kind: 'led',
      label: 'LED1',
      forwardV: 1.8,
      seriesOhm: 120,
      color: '#22c55e',
      pinA: 'B10',
      pinB: 'F10',
      rotationDeg: 0,
    },
  ],
  jumpers: [
    { id: 'j1', from: 'G10', to: 'top-', color: '#1e293b' },
  ],
  selectedProbeNet: 'col_top_10',
  undoStack: [],
  redoStack: [],
};

/** Parse a breadboard hole or rail id into its internal conductive tie-strip id. */
/** @param {unknown} holeId @returns {string | null} */
export function tieStripForHole(holeId) {
  if (typeof holeId !== 'string') return null;
  const h = holeId.trim();
  if (RAIL_IDS.includes(h)) return `rail_${h}`;
  const hu = h.toUpperCase();
  if (UNO_PIN_BY_ID.has(hu)) {
    if (hu === 'UNO_5V') return 'rail_top+';
    if (hu === 'UNO_GND') return 'rail_top-';
    return hu.toLowerCase();
  }
  const m = /^([A-Ja-j])([1-9]|[12][0-9]|30)$/.exec(h);
  if (!m) return null;
  const row = m[1].toUpperCase();
  const col = Number(m[2]);
  return TOP_ROWS.includes(row) ? `col_top_${col}` : `col_bot_${col}`;
}

/** Convert a breadboard hole/rail into normalized board coordinates in mm (x in [-42..42], z in [-24..24]). */
/** @param {unknown} holeId */
export function holeCoordsMm(holeId) {
  const pitch = 2.54;
  if (holeId === 'top+') return { x: -34, z: -21.5, row: 'top+', col: 2 };
  if (holeId === 'top-') return { x: -34, z: -18.5, row: 'top-', col: 2 };
  if (holeId === 'bot+') return { x: -34, z: 18.5, row: 'bot+', col: 2 };
  if (holeId === 'bot-') return { x: -34, z: 21.5, row: 'bot-', col: 2 };
  const hu = String(holeId ?? '').trim().toUpperCase();
  const uno = UNO_PIN_BY_ID.get(hu);
  if (uno) return { x: uno.xMm, z: uno.zMm, row: 'uno', col: 0, isUno: true };
  const m = /^([A-Ja-j])([1-9]|[12][0-9]|30)$/.exec(String(holeId).trim());
  if (!m) return { x: 0, z: 0, row: 'E', col: 15 };
  const row = m[1].toUpperCase();
  const col = Number(m[2]);
  const x = (col - 15.5) * pitch;
  const topIdx = TOP_ROWS.indexOf(row);
  if (topIdx >= 0) {
    return { x, z: -13.5 + topIdx * pitch, row, col };
  }
  const botIdx = BOT_ROWS.indexOf(row);
  return { x, z: 3.3 + botIdx * pitch, row, col };
}

class UnionFind {
  constructor() {
    /** @type {Map<string, string>} */
    this.parent = new Map();
  }
  /** @param {string} x */
  add(x) {
    if (!this.parent.has(x)) this.parent.set(x, x);
  }
  /** @param {string} x @returns {string} */
  find(x) {
    this.add(x);
    let r = x;
    while (this.parent.get(r) !== r) r = /** @type {string} */ (this.parent.get(r));
    let cur = x;
    while (this.parent.get(cur) !== r) {
      const nxt = /** @type {string} */ (this.parent.get(cur));
      this.parent.set(cur, r);
      cur = nxt;
    }
    return r;
  }
  /** @param {string} a @param {string} b */
  union(a, b) {
    const ra = this.find(a);
    const rb = this.find(b);
    if (ra === rb) return;
    // Canonical deterministic representative: gnd < vdd < lexicographic
    const rank = (/** @type {string} */ k) => (k === 'rail_top-' || k === 'rail_bot-' ? 0 : k === 'rail_top+' || k === 'rail_bot+' ? 1 : 2);
    const ka = rank(ra);
    const kb = rank(rb);
    if (ka < kb || (ka === kb && ra < rb)) this.parent.set(rb, ra);
    else this.parent.set(ra, rb);
  }
}

/**
 * Resolve one canonical electrical netlist from board components and jumpers.
 * Guarantees Breadboard, 2D Schematic, and 3D PCB read the exact same net graph.
 */
/** @param {any} board */
export function buildCanonicalBoardNetlist(board) {
  const uf = new UnionFind();
  // Always register top power rails; tie bottom rails only when jumped or populated.
  uf.add('rail_top+');
  uf.add('rail_top-');

  const components = Array.isArray(board?.components) ? board.components : [];
  const jumpers = Array.isArray(board?.jumpers) ? board.jumpers : [];

  for (const c of components) {
    const ta = tieStripForHole(c.pinA);
    const tb = tieStripForHole(c.pinB);
    if (ta) uf.add(ta);
    if (tb) uf.add(tb);
  }

  for (const j of jumpers) {
    const ta = tieStripForHole(j.from);
    const tb = tieStripForHole(j.to);
    if (ta && tb) uf.union(ta, tb);
  }

  // Name canonical nets cleanly: `gnd` for negative rail, `vdd` for positive rail.
  const gndRoot = uf.find('rail_top-');
  const vddRoot = uf.find('rail_top+');
  const powerRailShort = gndRoot === vddRoot;

  const netNameForStrip = (/** @type {string} */ strip) => {
    const r = uf.find(strip);
    if (r === gndRoot) return 'gnd';
    if (r === vddRoot) return 'vdd';
    return r;
  };

  const netNameForHole = (/** @type {unknown} */ hole) => {
    const strip = tieStripForHole(hole);
    return strip ? netNameForStrip(strip) : 'nc';
  };

  const netSet = new Set(['gnd', 'vdd']);
  const resolvedComponents = components.map((/** @type {any} */ c) => {
    const netA = netNameForHole(c.pinA);
    const netB = netNameForHole(c.pinB);
    if (netA !== 'nc') netSet.add(netA);
    if (netB !== 'nc') netSet.add(netB);
    return {
      ...c,
      netA,
      netB,
    };
  });

  const resolvedJumpers = jumpers.map((/** @type {any} */ j) => ({
    ...j,
    net: netNameForHole(j.from),
  }));

  const nets = Array.from(netSet).sort((a, b) => {
    if (a === 'gnd') return -1;
    if (b === 'gnd') return 1;
    if (a === 'vdd') return -1;
    if (b === 'vdd') return 1;
    return a.localeCompare(b);
  });

  // Deterministic canonical netlist signature shared by Breadboard, Schematic, and PCB views.
  const canonicalEdges = [
    ...resolvedComponents.map((/** @type {any} */ c) => `${c.id}:${c.kind}:${c.netA}->${c.netB}:${c.valueOhm ?? c.forwardV ?? 0}`),
    ...resolvedJumpers.map((/** @type {any} */ j) => `wire:${j.from}-${j.to}=${j.net}`),
  ].sort();

  const fingerprint = fnv1aHex(JSON.stringify({
    supplyV: Number(board?.supplyV ?? 5.0),
    nets,
    edges: canonicalEdges,
  }));

  // Build ep-kernel MNA `circuitDc` payload (zero external simulators).
  const supplyV = Math.max(0.5, Math.min(12.0, Number(board?.supplyV ?? 5.0)));
  /** @type {Array<{ kind: string, a: string, b: string, v?: number, r?: number, label: string }>} */
  const mnaElements = [
    { kind: 'vSource', a: 'vdd', b: 'gnd', v: supplyV, label: 'V_BOARD' },
  ];
  for (const c of resolvedComponents) {
    if (c.netA === c.netB || c.netA === 'nc' || c.netB === 'nc') continue;
    if (c.kind === 'resistor') {
      mnaElements.push({
        kind: 'resistor',
        a: c.netA,
        b: c.netB,
        r: Math.max(1.0, Number(c.valueOhm ?? 1000)),
        label: c.label,
      });
    } else if (c.kind === 'led') {
      // Piece-wise linear forward-conducting LED branch (R_series + effective forward drop resistance)
      const rEff = Math.max(80.0, Number(c.seriesOhm ?? 120) + 180.0);
      mnaElements.push({
        kind: 'resistor',
        a: c.netA,
        b: c.netB,
        r: rEff,
        label: c.label,
      });
    } else if (c.kind === 'capacitor') {
      // High DC leakage impedance so DC MNA matrix remains strictly non-singular
      mnaElements.push({
        kind: 'resistor',
        a: c.netA,
        b: c.netB,
        r: 1e7,
        label: c.label,
      });
    } else if (c.kind === 'button') {
      mnaElements.push({
        kind: 'resistor',
        a: c.netA,
        b: c.netB,
        r: c.pressed ? 0.5 : 1e7,
        label: c.label,
      });
    }
  }
  // Tiny gmin bleed on floating non-gnd nets so every placed node solves cleanly
  for (const n of nets) {
    if (n !== 'gnd' && n !== 'vdd') {
      mnaElements.push({ kind: 'resistor', a: n, b: 'gnd', r: 1e8, label: `GMIN_${n}` });
    }
  }

  return {
    supplyV,
    nets,
    components: resolvedComponents,
    jumpers: resolvedJumpers,
    powerRailShort,
    fault: powerRailShort
      ? 'POWER_RAIL_SHORT: positive rail (top+) is shorted directly to ground rail (top-)!'
      : null,
    fingerprint,
    mnaPayload: powerRailShort
      ? null
      : {
          kind: 'circuitDc',
          nodes: nets,
          elements: mnaElements,
        },
    // View projections (all derived from the exact same canonical graph)
    views: {
      breadboard: { netlistFingerprint: fingerprint, netCount: nets.length, componentCount: resolvedComponents.length },
      schematic: { netlistFingerprint: fingerprint, netCount: nets.length, componentCount: resolvedComponents.length },
      pcb: { netlistFingerprint: fingerprint, netCount: nets.length, componentCount: resolvedComponents.length },
    },
  };
}

/** Compute per-component branch currents (mA) and LED brightness from solved node voltages. */
/** @param {any} netlist @param {Record<string, number> | null | undefined} nodeVoltages */
export function deriveBranchTelemetry(netlist, nodeVoltages) {
  /** @type {Record<string, { id: string, label: string, netA: string, netB: string, vA: number, vB: number, vDrop: number, currentMa: number, lit: boolean }>} */
  const branches = {};
  for (const c of netlist.components) {
    const va = Number(nodeVoltages?.[c.netA] ?? 0);
    const vb = Number(nodeVoltages?.[c.netB] ?? 0);
    const dv = va - vb;
    let currentMa = 0;
    let lit = false;
    if (c.kind === 'resistor') {
      currentMa = (dv / Math.max(1, Number(c.valueOhm ?? 1000))) * 1e3;
    } else if (c.kind === 'led') {
      const vf = Number(c.forwardV ?? 1.8);
      if (dv > vf * 0.7) {
        currentMa = ((dv - vf * 0.65) / Math.max(50, Number(c.seriesOhm ?? 120) + 100)) * 1e3;
        lit = currentMa > 0.5;
      }
    } else if (c.kind === 'button') {
      currentMa = c.pressed ? (dv / 0.5) * 1e3 : 0;
    }
    branches[c.id] = {
      id: c.id,
      label: c.label,
      netA: c.netA,
      netB: c.netB,
      vA: va,
      vB: vb,
      vDrop: dv,
      currentMa,
      lit,
    };
  }
  return branches;
}

/** Push a reversible board edit onto the board undo stack (max 50 entries). */
/** @param {any} currentBoard @param {Record<string, unknown>} nextPatch */
export function commitBoardEdit(currentBoard, nextPatch) {
  const snapshot = JSON.stringify({
    viewMode: currentBoard.viewMode,
    supplyV: currentBoard.supplyV,
    components: currentBoard.components,
    jumpers: currentBoard.jumpers,
    selectedProbeNet: currentBoard.selectedProbeNet,
  });
  const undoStack = [...(currentBoard.undoStack ?? []), snapshot].slice(-50);
  return {
    ...currentBoard,
    ...nextPatch,
    undoStack,
    redoStack: [],
  };
}

/** @param {any} currentBoard */
export function undoBoardEdit(currentBoard) {
  const undoStack = [...(currentBoard.undoStack ?? [])];
  if (undoStack.length === 0) return null;
  const prevRaw = undoStack.pop();
  const prev = JSON.parse(prevRaw);
  const currentSnapshot = JSON.stringify({
    viewMode: currentBoard.viewMode,
    supplyV: currentBoard.supplyV,
    components: currentBoard.components,
    jumpers: currentBoard.jumpers,
    selectedProbeNet: currentBoard.selectedProbeNet,
  });
  return {
    ...currentBoard,
    ...prev,
    undoStack,
    redoStack: [...(currentBoard.redoStack ?? []), currentSnapshot].slice(-50),
  };
}

/** @param {any} currentBoard */
export function redoBoardEdit(currentBoard) {
  const redoStack = [...(currentBoard.redoStack ?? [])];
  if (redoStack.length === 0) return null;
  const nextRaw = redoStack.pop();
  const next = JSON.parse(nextRaw);
  const currentSnapshot = JSON.stringify({
    viewMode: currentBoard.viewMode,
    supplyV: currentBoard.supplyV,
    components: currentBoard.components,
    jumpers: currentBoard.jumpers,
    selectedProbeNet: currentBoard.selectedProbeNet,
  });
  return {
    ...currentBoard,
    ...next,
    undoStack: [...(currentBoard.undoStack ?? []), currentSnapshot].slice(-50),
    redoStack,
  };
}

/** @param {string} str @returns {string} */
function fnv1aHex(str) {
  let h1 = 0x811c9dc5;
  let h2 = 0x01000193;
  for (let i = 0; i < str.length; i++) {
    const ch = str.charCodeAt(i);
    h1 = Math.imul(h1 ^ ch, 0x01000193) >>> 0;
    h2 = Math.imul(h2 ^ ((ch + i) & 0xff), 0x85ebca6b) >>> 0;
  }
  return h1.toString(16).padStart(8, '0') + h2.toString(16).padStart(8, '0');
}
// ===========================================================================
// TODO V3-011 — Bidirectional 2D Schematic <-> PCB Copper/Footprints <-> 3D Scene
// & Transistor Schematic <-> Silicon Mask Polygons <-> 3D Die Synchronization
// ===========================================================================

/** @param {any} fp @returns {Array<{ id: string, refdes: string, pin: string, net: string, xMm: number, yMm: number, layer: string }>} */
function extractAbsolutePads(fp) {
  const rad = ((Number(fp?.rotationDeg) || 0) * Math.PI) / 180;
  const c = Math.cos(rad);
  const s = Math.sin(rad);
  const fx = Number(fp?.xMm) || 0;
  const fy = Number(fp?.yMm) || 0;
  const refdes = String(fp?.refdes || fp?.id || 'U?');
  const layer = String(fp?.layer || 'FCu');
  const pads = Array.isArray(fp?.pads) ? fp.pads : [];
  return pads.map((/** @type {any} */ p, /** @type {number} */ idx) => {
    const lx = Number(p?.localXMm ?? p?.xMm ?? 0);
    const ly = Number(p?.localYMm ?? p?.yMm ?? 0);
    const pin = String(p?.name ?? p?.pin ?? p?.number ?? (idx + 1));
    return {
      id: `${refdes}.${pin}`,
      refdes,
      pin,
      net: String(p?.net ?? ''),
      xMm: fx + lx * c - ly * s,
      yMm: fy + lx * s + ly * c,
      layer: String(p?.layer || layer),
    };
  });
}

/** @param {number} ax @param {number} ay @param {number} bx @param {number} by @param {number} cx @param {number} cy @param {number} dx @param {number} dy */
function segmentsIntersect2D(ax, ay, bx, by, cx, cy, dx, dy) {
  const cross = (/** @type {number} */ ux, /** @type {number} */ uy, /** @type {number} */ vx, /** @type {number} */ vy) => ux * vy - uy * vx;
  const d1 = cross(dx - cx, dy - cy, ax - cx, ay - cy);
  const d2 = cross(dx - cx, dy - cy, bx - cx, by - cy);
  const d3 = cross(bx - ax, by - ay, cx - ax, cy - ay);
  const d4 = cross(bx - ax, by - ay, dx - ax, dy - ay);
  if (((d1 > 0 && d2 < 0) || (d1 < 0 && d2 > 0)) && ((d3 > 0 && d4 < 0) || (d3 < 0 && d4 > 0))) {
    return true;
  }
  const onSeg = (/** @type {number} */ px, /** @type {number} */ py, /** @type {number} */ qx, /** @type {number} */ qy, /** @type {number} */ rx, /** @type {number} */ ry) =>
    rx >= Math.min(px, qx) - 1e-6 &&
    rx <= Math.max(px, qx) + 1e-6 &&
    ry >= Math.min(py, qy) - 1e-6 &&
    ry <= Math.max(py, qy) + 1e-6;
  if (Math.abs(d1) < 1e-6 && onSeg(cx, cy, dx, dy, ax, ay)) return true;
  if (Math.abs(d2) < 1e-6 && onSeg(cx, cy, dx, dy, bx, by)) return true;
  if (Math.abs(d3) < 1e-6 && onSeg(ax, ay, bx, by, cx, cy)) return true;
  if (Math.abs(d4) < 1e-6 && onSeg(ax, ay, bx, by, dx, dy)) return true;
  return false;
}

/** @param {number} px @param {number} py @param {number} ax @param {number} ay @param {number} bx @param {number} by */
function pointToSegmentDist(px, py, ax, ay, bx, by) {
  const vx = bx - ax;
  const vy = by - ay;
  const lenSq = vx * vx + vy * vy;
  if (lenSq <= 1e-12) return Math.hypot(px - ax, py - ay);
  const t = Math.max(0, Math.min(1, ((px - ax) * vx + (py - ay) * vy) / lenSq));
  return Math.hypot(px - (ax + t * vx), py - (ay + t * vy));
}

/**
 * Compute live Minimum Spanning Tree (MST) ratsnest airwires per net over a PCB assembly.
 * Pads already joined by copper segments or vias on the same net collapse into one connected cluster.
 * @param {any} assembly
 */
export function computeMstRatsnest(assembly) {
  const footprints = Array.isArray(assembly?.footprints) ? assembly.footprints : [];
  const segments = Array.isArray(assembly?.board?.segments) ? assembly.board.segments : [];
  const vias = Array.isArray(assembly?.board?.vias) ? assembly.board.vias : [];

  /** @type {Map<string, Array<{ id: string, refdes: string, pin: string, net: string, xMm: number, yMm: number, layer: string }>>} */
  const padsByNet = new Map();
  for (const fp of footprints) {
    for (const pad of extractAbsolutePads(fp)) {
      if (!pad.net) continue;
      const list = padsByNet.get(pad.net) ?? [];
      list.push(pad);
      padsByNet.set(pad.net, list);
    }
  }

  /** @type {Array<{ net: string, fromId: string, toId: string, x1Mm: number, y1Mm: number, x2Mm: number, y2Mm: number, lengthMm: number }>} */
  const airwires = [];
  /** @type {Record<string, number>} */
  const perNetUnrouted = {};
  const touchTolMm = 0.45;

  for (const [net, pads] of padsByNet.entries()) {
    if (pads.length < 2) {
      perNetUnrouted[net] = 0;
      continue;
    }
    const netSegs = segments.filter((/** @type {any} */ s) => String(s?.net || '') === net);
    const netVias = vias.filter((/** @type {any} */ v) => String(v?.net || '') === net);

    // Union-Find over pads + segment endpoints + vias on this net
    const nPads = pads.length;
    const totalNodes = nPads + netSegs.length * 2 + netVias.length;
    const parent = Array.from({ length: totalNodes }, (_, i) => i);
    const find = (/** @type {number} */ x) => {
      let r = x;
      while (parent[r] !== r) r = parent[r];
      let cur = x;
      while (cur !== r) {
        const nxt = parent[cur];
        parent[cur] = r;
        cur = nxt;
      }
      return r;
    };
    const unite = (/** @type {number} */ a, /** @type {number} */ b) => {
      const ra = find(a);
      const rb = find(b);
      if (ra !== rb) parent[rb] = ra;
    };

    /** @type {Array<{ x: number, y: number, layer: string | null }>} */
    const coords = pads.map((p) => ({ x: p.xMm, y: p.yMm, layer: p.layer }));
    for (let i = 0; i < netSegs.length; i += 1) {
      const seg = netSegs[i];
      const idxA = coords.length;
      coords.push({ x: Number(seg.x1_mm ?? seg.x1Mm ?? 0), y: Number(seg.y1_mm ?? seg.y1Mm ?? 0), layer: String(seg.layer || 'FCu') });
      const idxB = coords.length;
      coords.push({ x: Number(seg.x2_mm ?? seg.x2Mm ?? 0), y: Number(seg.y2_mm ?? seg.y2Mm ?? 0), layer: String(seg.layer || 'FCu') });
      unite(idxA, idxB);
    }
    for (let i = 0; i < netVias.length; i += 1) {
      const v = netVias[i];
      coords.push({ x: Number(v.x_mm ?? v.xMm ?? 0), y: Number(v.y_mm ?? v.yMm ?? 0), layer: null });
    }

    for (let i = 0; i < coords.length; i += 1) {
      for (let j = i + 1; j < coords.length; j += 1) {
        const sameLayer = coords[i].layer === null || coords[j].layer === null || coords[i].layer === coords[j].layer;
        if (!sameLayer) continue;
        if (Math.hypot(coords[i].x - coords[j].x, coords[i].y - coords[j].y) <= touchTolMm) {
          unite(i, j);
        }
      }
    }

    // Group pads by connected component root, then run Prim's MST between clusters
    /** @type {Map<number, number[]>} */
    const clusters = new Map();
    for (let i = 0; i < nPads; i += 1) {
      const r = find(i);
      const grp = clusters.get(r) ?? [];
      grp.push(i);
      clusters.set(r, grp);
    }
    const clusterList = Array.from(clusters.values());
    if (clusterList.length <= 1) {
      perNetUnrouted[net] = 0;
      continue;
    }

    const inTree = new Set([0]);
    let netUnrouted = 0;
    while (inTree.size < clusterList.length) {
      let bestDist = Infinity;
      let bestToCluster = -1;
      let bestPadA = -1;
      let bestPadB = -1;
      for (const ci of inTree) {
        for (let cj = 0; cj < clusterList.length; cj += 1) {
          if (inTree.has(cj)) continue;
          for (const pi of clusterList[ci]) {
            for (const pj of clusterList[cj]) {
              const d = Math.hypot(pads[pi].xMm - pads[pj].xMm, pads[pi].yMm - pads[pj].yMm);
              if (d < bestDist) {
                bestDist = d;
                bestToCluster = cj;
                bestPadA = pi;
                bestPadB = pj;
              }
            }
          }
        }
      }
      if (bestToCluster < 0) break;
      inTree.add(bestToCluster);
      netUnrouted += 1;
      airwires.push({
        net,
        fromId: pads[bestPadA].id,
        toId: pads[bestPadB].id,
        x1Mm: Number(pads[bestPadA].xMm.toFixed(3)),
        y1Mm: Number(pads[bestPadA].yMm.toFixed(3)),
        x2Mm: Number(pads[bestPadB].xMm.toFixed(3)),
        y2Mm: Number(pads[bestPadB].yMm.toFixed(3)),
        lengthMm: Number(bestDist.toFixed(3)),
      });
    }
    perNetUnrouted[net] = netUnrouted;
  }

  return {
    airwires,
    unroutedCount: airwires.length,
    perNetUnrouted,
  };
}

/**
 * Detect same-layer copper short-circuit overlaps between distinct nets fail-closed.
 * @param {any} assembly
 */
export function detectCopperShortCircuits(assembly) {
  const segments = Array.isArray(assembly?.board?.segments) ? assembly.board.segments : [];
  /** @type {Array<{ code: string, layer: string, netA: string, netB: string, segA: string, segB: string, message: string }>} */
  const shorts = [];

  for (let i = 0; i < segments.length; i += 1) {
    const a = segments[i];
    const netA = String(a?.net || '');
    const layerA = String(a?.layer || 'FCu');
    const ax1 = Number(a?.x1_mm ?? a?.x1Mm ?? 0);
    const ay1 = Number(a?.y1_mm ?? a?.y1Mm ?? 0);
    const ax2 = Number(a?.x2_mm ?? a?.x2Mm ?? 0);
    const ay2 = Number(a?.y2_mm ?? a?.y2Mm ?? 0);
    const wa = Number(a?.width_mm ?? a?.widthMm ?? 0.25);

    for (let j = i + 1; j < segments.length; j += 1) {
      const b = segments[j];
      const netB = String(b?.net || '');
      const layerB = String(b?.layer || 'FCu');
      if (layerA !== layerB || !netA || !netB || netA === netB) continue;

      const bx1 = Number(b?.x1_mm ?? b?.x1Mm ?? 0);
      const by1 = Number(b?.y1_mm ?? b?.y1Mm ?? 0);
      const bx2 = Number(b?.x2_mm ?? b?.x2Mm ?? 0);
      const by2 = Number(b?.y2_mm ?? b?.y2Mm ?? 0);
      const wb = Number(b?.width_mm ?? b?.widthMm ?? 0.25);
      const minCenterDist = (wa + wb) * 0.5;

      const crossed = segmentsIntersect2D(ax1, ay1, ax2, ay2, bx1, by1, bx2, by2);
      const minDist = Math.min(
        pointToSegmentDist(ax1, ay1, bx1, by1, bx2, by2),
        pointToSegmentDist(ax2, ay2, bx1, by1, bx2, by2),
        pointToSegmentDist(bx1, by1, ax1, ay1, ax2, ay2),
        pointToSegmentDist(bx2, by2, ax1, ay1, ax2, ay2)
      );
      if (crossed || minDist < minCenterDist - 1e-6) {
        const idA = String(a?.id || `seg_${i}`);
        const idB = String(b?.id || `seg_${j}`);
        shorts.push({
          code: 'SHORT_CIRCUIT_OVERLAP',
          layer: layerA,
          netA,
          netB,
          segA: idA,
          segB: idB,
          message: `Short-circuit overlap on ${layerA} between ${idA} (${netA}) and ${idB} (${netB})`,
        });
      }
    }
  }
  return shorts;
}

/**
 * Normalize schematic parts from either `buildCanonicalBoardNetlist(...)` or a lightweight
 * `{ components: [{ id, refdes, kind, pins: [{ pin, net }] }] }` descriptor.
 * @param {any} schematicNetlist
 */
function normalizeSchematicParts(schematicNetlist) {
  /** @type {Array<{ refdes: string, id: string, kind: string, pins: Array<{ pin: string, net: string }> }>} */
  const out = [];
  if (!schematicNetlist || typeof schematicNetlist !== 'object') return out;

  if (Array.isArray(schematicNetlist.components)) {
    for (const c of schematicNetlist.components) {
      const refdes = String(c.refdes || c.label || c.id || '').toUpperCase();
      if (!refdes) continue;
      /** @type {Array<{ pin: string, net: string }>} */
      const pins = Array.isArray(c.pins)
        ? c.pins.map((/** @type {any} */ p, /** @type {number} */ idx) => ({
            pin: String(p.pin ?? p.name ?? (idx + 1)),
            net: String(p.net ?? ''),
          }))
        : [
            { pin: '1', net: String(c.netA ?? c.nodeA ?? c.pinA ?? '') },
            { pin: '2', net: String(c.netB ?? c.nodeB ?? c.pinB ?? '') },
          ].filter((p) => p.net.length > 0);
      out.push({ refdes, id: String(c.id || refdes.toLowerCase()), kind: String(c.kind || 'resistor'), pins });
    }
    return out;
  }

  if (Array.isArray(schematicNetlist.elements)) {
    for (const el of schematicNetlist.elements) {
      if (el.kind === 'vSource') continue;
      const refdes = String(el.label || el.id || '').toUpperCase();
      if (!refdes) continue;
      /** @type {Array<{ pin: string, net: string }>} */
      const pins = [];
      if (el.a) pins.push({ pin: '1', net: String(el.a) });
      if (el.b) pins.push({ pin: '2', net: String(el.b) });
      out.push({ refdes, id: String(el.id || refdes.toLowerCase()), kind: String(el.kind || 'resistor'), pins });
    }
  }
  return out;
}

/**
 * Deterministic incremental diff between 2D Schematic Netlist and 2D/3D PCB Assembly.
 * Immediately surfaces missing footprints, ORPHANED_FOOTPRINT, RENAMED_NET,
 * SHORT_CIRCUIT_OVERLAP, and live MST ratsnest airwires.
 * @param {any} schematicNetlist
 * @param {any} assembly
 */
export function diffSchematicAndPcb(schematicNetlist, assembly) {
  const schParts = normalizeSchematicParts(schematicNetlist);
  const footprints = Array.isArray(assembly?.footprints) ? assembly.footprints : [];

  const schByRef = new Map(schParts.map((p) => [p.refdes, p]));
  const fpByRef = new Map(footprints.map((/** @type {any} */ f) => [String(f.refdes || f.id || '').toUpperCase(), f]));

  /** @type {Array<{ refdes: string, kind: string, pins: Array<{ pin: string, net: string }> }>} */
  const missingFootprints = [];
  /** @type {Array<{ code: string, refdes: string, message: string }>} */
  const orphanedFootprints = [];
  /** @type {Array<{ code: string, refdes: string, pin: string, schematicNet: string, pcbNet: string, message: string }>} */
  const renamedNets = [];

  for (const part of schParts) {
    const fp = fpByRef.get(part.refdes);
    if (!fp) {
      missingFootprints.push({ refdes: part.refdes, kind: part.kind, pins: part.pins });
      continue;
    }
    const pads = Array.isArray(fp.pads) ? fp.pads : [];
    for (let i = 0; i < part.pins.length; i += 1) {
      const sp = part.pins[i];
      const pad = pads.find((/** @type {any} */ p) => String(p.name ?? p.pin ?? p.number) === sp.pin) ?? pads[i];
      if (!pad) continue;
      const pcbNet = String(pad.net ?? '');
      if (sp.net && pcbNet && sp.net !== pcbNet) {
        renamedNets.push({
          code: 'RENAMED_NET',
          refdes: part.refdes,
          pin: sp.pin,
          schematicNet: sp.net,
          pcbNet,
          message: `Net divergence on ${part.refdes}.${sp.pin}: schematic='${sp.net}' vs PCB='${pcbNet}'`,
        });
      }
    }
  }

  for (const [refdes] of fpByRef.entries()) {
    if (schParts.length > 0 && !schByRef.has(refdes)) {
      orphanedFootprints.push({
        code: 'ORPHANED_FOOTPRINT',
        refdes,
        message: `Orphaned PCB footprint '${refdes}' does not exist in schematic`,
      });
    }
  }

  const shortCircuits = detectCopperShortCircuits(assembly);
  const ratsnest = computeMstRatsnest(assembly);
  const ercErrorCount =
    missingFootprints.length +
    orphanedFootprints.length +
    renamedNets.length +
    shortCircuits.length +
    ratsnest.unroutedCount;

  const syncDigest = fnv1aHex(
    JSON.stringify({
      m: missingFootprints.map((x) => x.refdes).sort(),
      o: orphanedFootprints.map((x) => x.refdes).sort(),
      r: renamedNets.map((x) => `${x.refdes}.${x.pin}:${x.schematicNet}->${x.pcbNet}`).sort(),
      s: shortCircuits.map((x) => `${x.segA}:${x.segB}`).sort(),
      u: ratsnest.unroutedCount,
    })
  );

  return {
    missingFootprints,
    orphanedFootprints,
    renamedNets,
    shortCircuits,
    ratsnest,
    ercErrorCount,
    ercClean: ercErrorCount === 0,
    syncDigest,
  };
}

/**
 * Forward-annotate schematic edits into a PCB assembly + 3D mesh diff operations.
 * @param {any} schematicNetlist
 * @param {any} assembly
 * @param {{ pruneOrphans?: boolean }} [opts]
 */
export function applyForwardAnnotation(schematicNetlist, assembly, opts = {}) {
  const next = JSON.parse(JSON.stringify(assembly || { board: { name: 'synced_pcb', width_mm: 50, height_mm: 40, segments: [], vias: [] }, footprints: [], pours: [] }));
  if (!Array.isArray(next.footprints)) next.footprints = [];
  const schParts = normalizeSchematicParts(schematicNetlist);
  const schByRef = new Map(schParts.map((p) => [p.refdes, p]));

  /** @type {string[]} */
  const addedIds = [];
  /** @type {string[]} */
  const updatedIds = [];
  /** @type {string[]} */
  const removedIds = [];

  for (let i = 0; i < schParts.length; i += 1) {
    const part = schParts[i];
    const existing = next.footprints.find((/** @type {any} */ f) => String(f.refdes || '').toUpperCase() === part.refdes);
    if (!existing) {
      const idx = next.footprints.length;
      const xMm = 8 + (idx % 5) * 8;
      const yMm = 8 + Math.floor(idx / 5) * 8;
      const fp = {
        id: `fp_${part.refdes.toLowerCase()}`,
        refdes: part.refdes,
        package: part.kind === 'ic' ? 'SOIC8' : '0603',
        xMm,
        yMm,
        rotationDeg: 0,
        layer: 'FCu',
        pads: part.pins.map((pin, pIdx) => ({
          name: pin.pin,
          localXMm: pIdx === 0 ? -0.8 : 0.8 + (pIdx - 1) * 1.27,
          localYMm: 0,
          net: pin.net,
        })),
      };
      next.footprints.push(fp);
      addedIds.push(part.refdes);
    } else {
      let changed = false;
      const pads = Array.isArray(existing.pads) ? existing.pads : [];
      for (let pIdx = 0; pIdx < part.pins.length; pIdx += 1) {
        const sp = part.pins[pIdx];
        const pad = pads.find((/** @type {any} */ p) => String(p.name ?? p.pin ?? p.number) === sp.pin) ?? pads[pIdx];
        if (pad && pad.net !== sp.net) {
          pad.net = sp.net;
          changed = true;
        }
      }
      if (changed) updatedIds.push(part.refdes);
    }
  }

  if (opts.pruneOrphans) {
    next.footprints = next.footprints.filter((/** @type {any} */ f) => {
      const ref = String(f.refdes || '').toUpperCase();
      if (!schByRef.has(ref)) {
        removedIds.push(ref);
        return false;
      }
      return true;
    });
  }

  const diff = diffSchematicAndPcb(schematicNetlist, next);
  return {
    assembly: next,
    diff,
    meshOperations: { addedIds, updatedIds, removedIds },
  };
}

/**
 * Backward-annotate PCB footprint net changes into schematic component descriptors.
 * Flags orphaned footprints fail-closed without silently deleting schematic entities.
 * @param {any} assembly
 * @param {any} schematicDescriptor
 */
export function applyBackwardAnnotation(assembly, schematicDescriptor) {
  const next = JSON.parse(JSON.stringify(schematicDescriptor || { components: [] }));
  if (!Array.isArray(next.components)) next.components = [];
  const footprints = Array.isArray(assembly?.footprints) ? assembly.footprints : [];
  /** @type {Array<{ refdes: string, pin: string, fromNet: string, toNet: string }>} */
  const netUpdates = [];
  /** @type {string[]} */
  const orphanedFootprints = [];

  for (const fp of footprints) {
    const ref = String(fp.refdes || '').toUpperCase();
    const comp = next.components.find((/** @type {any} */ c) => String(c.refdes || c.label || c.id || '').toUpperCase() === ref);
    if (!comp) {
      orphanedFootprints.push(ref);
      continue;
    }
    const pads = Array.isArray(fp.pads) ? fp.pads : [];
    if (Array.isArray(comp.pins)) {
      for (let i = 0; i < comp.pins.length; i += 1) {
        const sp = comp.pins[i];
        const pad = pads.find((/** @type {any} */ p) => String(p.name ?? p.pin ?? p.number) === String(sp.pin)) ?? pads[i];
        if (pad && pad.net && pad.net !== sp.net) {
          netUpdates.push({ refdes: ref, pin: String(sp.pin), fromNet: String(sp.net), toNet: String(pad.net) });
          sp.net = String(pad.net);
        }
      }
    }
  }
  return {
    schematic: next,
    netUpdates,
    orphanedFootprints,
  };
}

/**
 * Synchronize Transistor Schematic -> Physical Silicon Mask Polygons (nwell/diff/poly/met1) -> 3D Die meshes.
 * Detects same-layer cross-net polygon overlaps fail-closed (`MASK_SHORT_CIRCUIT`).
 * @param {Array<{ id: string, kind: string, position: [number, number], nodes?: string[], params?: Record<string, any> }>} components
 * @param {Array<{ from: string, to: string, busName?: string }>} [wires]
 */
export function syncSiliconMaskFromSchematic(components, wires = []) {
  const comps = Array.isArray(components) ? components : [];
  /** @type {Array<{ id: string, compId: string, layer: string, net: string, x0Um: number, y0Um: number, x1Um: number, y1Um: number, meshName: string }>} */
  const polygons = [];

  for (const c of comps) {
    const xUm = Number(c?.position?.[0] ?? 0) * 10.0;
    const yUm = Number(c?.position?.[1] ?? 0) * 10.0;
    const wUm = Math.max(0.4, Number(c?.params?.W_um ?? 1.0));
    const lUm = Math.max(0.15, Number(c?.params?.L_um ?? 0.15));
    const net0 = String(c?.nodes?.[0] ?? c.id);
    const net1 = String(c?.nodes?.[1] ?? c.id);
    const meshName = `sandbox-${c.id}`;

    if (c.kind === 'pmos') {
      polygons.push({ id: `${c.id}_nwell`, compId: c.id, layer: 'nwell', net: 'vdd', x0Um: xUm - 0.6, y0Um: yUm - 0.6, x1Um: xUm + wUm + 0.6, y1Um: yUm + 1.2, meshName });
    }
    if (c.kind === 'nmos' || c.kind === 'pmos') {
      polygons.push({ id: `${c.id}_diff`, compId: c.id, layer: 'diff', net: net1, x0Um: xUm, y0Um: yUm, x1Um: xUm + wUm, y1Um: yUm + 0.6, meshName });
      polygons.push({ id: `${c.id}_poly`, compId: c.id, layer: 'poly', net: net0, x0Um: xUm + wUm * 0.5 - lUm * 0.5, y0Um: yUm - 0.25, x1Um: xUm + wUm * 0.5 + lUm * 0.5, y1Um: yUm + 0.85, meshName });
      polygons.push({ id: `${c.id}_met1`, compId: c.id, layer: 'met1', net: net1, x0Um: xUm, y0Um: yUm + 0.1, x1Um: xUm + wUm, y1Um: yUm + 0.5, meshName });
    } else {
      polygons.push({ id: `${c.id}_met1`, compId: c.id, layer: 'met1', net: net0, x0Um: xUm, y0Um: yUm, x1Um: xUm + 1.2, y1Um: yUm + 0.5, meshName });
    }
  }

  /** @type {Array<{ code: string, layer: string, polyA: string, polyB: string, netA: string, netB: string, message: string }>} */
  const shorts = [];
  for (let i = 0; i < polygons.length; i += 1) {
    const a = polygons[i];
    for (let j = i + 1; j < polygons.length; j += 1) {
      const b = polygons[j];
      if (a.layer !== b.layer || a.net === b.net || a.compId === b.compId) continue;
      const overlapX = Math.min(a.x1Um, b.x1Um) - Math.max(a.x0Um, b.x0Um);
      const overlapY = Math.min(a.y1Um, b.y1Um) - Math.max(a.y0Um, b.y0Um);
      if (overlapX > 1e-6 && overlapY > 1e-6) {
        shorts.push({
          code: 'MASK_SHORT_CIRCUIT',
          layer: a.layer,
          polyA: a.id,
          polyB: b.id,
          netA: a.net,
          netB: b.net,
          message: `Silicon ${a.layer} short between ${a.id} (${a.net}) and ${b.id} (${b.net})`,
        });
      }
    }
  }

  return {
    polygons,
    shorts,
    wireCount: Array.isArray(wires) ? wires.length : 0,
    clean: shorts.length === 0,
  };
}