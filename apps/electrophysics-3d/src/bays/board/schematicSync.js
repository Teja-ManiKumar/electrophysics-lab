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
