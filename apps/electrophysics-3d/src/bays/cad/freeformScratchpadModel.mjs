/**
 * TODO 7.1.1 — Universal 5-Lab 3D Freeform Scratchpad Build & Wire Model.
 * Pure import-free ES module so both apps/electrophysics-3d and Node tests
 * share identical validation, snapping, wiring, and .eplab schema compliance.
 */

export const SCRATCHPAD_WORKSPACES = ['silicon', 'logic', 'soc', 'board', 'quantum'];

export const SCRATCHPAD_GRID_STEP = 0.35;

/** @type {Record<string, Array<{ kind: string, label: string, category: string, defaultNodes: string[], defaultParams: Record<string, unknown>, colorHex: number, size: [number, number, number] }>>} */
export const SCRATCHPAD_CATALOG = {
  silicon: [
    { kind: 'nmos', label: 'NMOS Transistor', category: 'transistor', defaultNodes: ['gate', 'drain', 'gnd'], defaultParams: { W_um: 1.0, L_um: 0.15, vthV: 0.42 }, colorHex: 0xd97706, size: [0.5, 0.16, 0.34] },
    { kind: 'pmos', label: 'PMOS Transistor', category: 'transistor', defaultNodes: ['gate', 'drain', 'vdd'], defaultParams: { W_um: 2.0, L_um: 0.15, vthV: -0.45 }, colorHex: 0xf59e0b, size: [0.5, 0.16, 0.34] },
    { kind: 'resistor', label: 'Poly Resistor', category: 'passive', defaultNodes: ['drain', 'gnd'], defaultParams: { R: 1000 }, colorHex: 0x94a3b8, size: [0.48, 0.14, 0.24] },
    { kind: 'capacitor', label: 'MIM Capacitor', category: 'passive', defaultNodes: ['drain', 'gnd'], defaultParams: { cFf: 50 }, colorHex: 0x38bdf8, size: [0.46, 0.18, 0.32] },
    { kind: 'trace', label: 'Copper Trace', category: 'interconnect', defaultNodes: ['in', 'drain'], defaultParams: { widthUm: 10, lengthUm: 500 }, colorHex: 0xb87333, size: [0.56, 0.08, 0.18] },
    { kind: 'rail', label: 'VDD Rail', category: 'rail', defaultNodes: ['vdd'], defaultParams: { V: 1.8 }, colorHex: 0xef4444, size: [0.42, 0.2, 0.28] },
    { kind: 'gnd', label: 'GND Reference', category: 'rail', defaultNodes: ['gnd'], defaultParams: {}, colorHex: 0x475569, size: [0.42, 0.14, 0.28] },
    { kind: 'custom_device', label: 'Custom Silicon Device', category: 'custom', defaultNodes: ['in', 'out', 'vdd', 'gnd'], defaultParams: { W_um: 1.5, L_um: 0.15, gain: 1.0 }, colorHex: 0xa855f7, size: [0.54, 0.2, 0.38] },
  ],
  logic: [
    { kind: 'bin_nand', label: 'Binary NAND (R2)', category: 'binary_gate', defaultNodes: ['a', 'b', 'y'], defaultParams: { radix: 2, vddV: 1.8, delayPs: 18 }, colorHex: 0x10b981, size: [0.52, 0.18, 0.36] },
    { kind: 'bin_xor', label: 'Binary XOR (R2)', category: 'binary_gate', defaultNodes: ['a', 'b', 'y'], defaultParams: { radix: 2, vddV: 1.8, delayPs: 26 }, colorHex: 0x14b8a6, size: [0.52, 0.18, 0.36] },
    { kind: 'tern_min', label: 'Ternary MIN (R3)', category: 'ternary_gate', defaultNodes: ['a', 'b', 'y'], defaultParams: { radix: 3, vddV: 1.8, delayPs: 24 }, colorHex: 0x06b6d4, size: [0.54, 0.2, 0.38] },
    { kind: 'tern_inv', label: 'Ternary STI Inv (R3)', category: 'ternary_gate', defaultNodes: ['a', 'y'], defaultParams: { radix: 3, vddV: 1.8, delayPs: 16 }, colorHex: 0x0ea5e9, size: [0.48, 0.18, 0.34] },
    { kind: 'q4_and', label: 'Quaternary AND (R4)', category: 'quaternary_gate', defaultNodes: ['a', 'b', 'y'], defaultParams: { radix: 4, vddV: 1.8, delayPs: 28 }, colorHex: 0x8b5cf6, size: [0.56, 0.2, 0.4] },
    { kind: 'q4_inv', label: 'Quaternary Inv (R4)', category: 'quaternary_gate', defaultNodes: ['a', 'y'], defaultParams: { radix: 4, vddV: 1.8, delayPs: 19 }, colorHex: 0xa855f7, size: [0.48, 0.18, 0.34] },
    { kind: 'q4_half_adder', label: 'Q4 Half-Adder (R4)', category: 'quaternary_gate', defaultNodes: ['a', 'b', 'sum', 'carry'], defaultParams: { radix: 4, vddV: 1.8, delayPs: 42 }, colorHex: 0xc084fc, size: [0.64, 0.22, 0.44] },
    { kind: 'custom_gate', label: 'Custom Radix Gate', category: 'custom', defaultNodes: ['a', 'b', 'y'], defaultParams: { radix: 5, vddV: 1.8, expr: 'min(a,b)' }, colorHex: 0xec4899, size: [0.58, 0.22, 0.4] },
  ],
  soc: [
    { kind: 'cpu_core', label: 'Custom CPU Core', category: 'cpu', defaultNodes: ['bus_in', 'bus_out', 'irq'], defaultParams: { isa: 'rv32im', clockMhz: 400, powerW: 0.45 }, colorHex: 0x3b82f6, size: [0.76, 0.24, 0.62] },
    { kind: 'gpu_sm', label: 'Custom GPU Cluster', category: 'gpu', defaultNodes: ['axi_r', 'axi_w', 'sync'], defaultParams: { lanes: 32, clockMhz: 650, powerW: 3.2 }, colorHex: 0x22c55e, size: [0.84, 0.24, 0.66] },
    { kind: 'tpu_tile', label: 'Custom TPU Systolic Tile', category: 'tpu', defaultNodes: ['act_in', 'w_in', 'acc_out'], defaultParams: { gridP: 8, radix: 'q4', clockMhz: 700, powerW: 2.4 }, colorHex: 0xa855f7, size: [0.82, 0.26, 0.66] },
    { kind: 'sram_bank', label: 'Unified SRAM Bank', category: 'memory', defaultNodes: ['port_a', 'port_b'], defaultParams: { sizeKb: 512, bwGBps: 64, powerW: 0.8 }, colorHex: 0x06b6d4, size: [0.72, 0.2, 0.52] },
    { kind: 'noc_router', label: 'NoC Mesh Router', category: 'noc', defaultNodes: ['n', 's', 'e', 'w', 'local'], defaultParams: { flitBits: 128, powerW: 0.35 }, colorHex: 0xf59e0b, size: [0.54, 0.2, 0.54] },
    { kind: 'custom_accel', label: 'Custom Accelerator Block', category: 'custom', defaultNodes: ['in0', 'out0', 'ctrl'], defaultParams: { clockMhz: 500, powerW: 1.5 }, colorHex: 0xf43f5e, size: [0.78, 0.24, 0.58] },
  ],
  board: [
    { kind: 'pcb_resistor', label: 'PCB Resistor 0603', category: 'pcb_passive', defaultNodes: ['p1', 'p2'], defaultParams: { rOhm: 1000, powerRatingW: 0.1 }, colorHex: 0xd97706, size: [0.46, 0.14, 0.22] },
    { kind: 'pcb_capacitor', label: 'PCB MLCC Decap', category: 'pcb_passive', defaultNodes: ['p1', 'p2'], defaultParams: { cNf: 100, esrOhm: 0.05 }, colorHex: 0xca8a04, size: [0.42, 0.16, 0.24] },
    { kind: 'pcb_ic_dip', label: 'Custom IC Package', category: 'pcb_ic', defaultNodes: ['vdd', 'gnd', 'io0', 'io1'], defaultParams: { footprint: 'DIP16', vddV: 3.3, powerW: 0.25 }, colorHex: 0x334155, size: [0.74, 0.22, 0.44] },
    { kind: 'pcb_led', label: 'PCB Indicator LED', category: 'pcb_opt', defaultNodes: ['anode', 'cathode'], defaultParams: { forwardV: 1.8, seriesOhm: 120 }, colorHex: 0x22c55e, size: [0.34, 0.22, 0.34] },
    { kind: 'pcb_trace_stub', label: 'Controlled-Z Trace', category: 'pcb_trace', defaultNodes: ['a', 'b'], defaultParams: { widthMm: 0.35, lengthMm: 25, z0Ohm: 50 }, colorHex: 0xb87333, size: [0.66, 0.06, 0.16] },
    { kind: 'custom_pcb_part', label: 'Custom PCB Module', category: 'custom', defaultNodes: ['vdd', 'gnd', 'sig'], defaultParams: { footprint: 'QFN24', vddV: 3.3 }, colorHex: 0xec4899, size: [0.64, 0.22, 0.48] },
  ],
  quantum: [
    { kind: 'transmon_qubit', label: 'Transmon Qubit', category: 'qubit', defaultNodes: ['xy_drive', 'flux_z', 'readout'], defaultParams: { freqGhz: 5.15, anharmMhz: -250, t1Us: 85, t2Us: 60 }, colorHex: 0x38bdf8, size: [0.54, 0.22, 0.54] },
    { kind: 'tunable_coupler', label: 'Tunable ZZ Coupler', category: 'coupler', defaultNodes: ['q_left', 'q_right', 'flux'], defaultParams: { gMhz: 24, fluxBiasPhi0: 0.25 }, colorHex: 0xf59e0b, size: [0.46, 0.18, 0.32] },
    { kind: 'readout_resonator', label: 'Readout Resonator', category: 'resonator', defaultNodes: ['feedline', 'qubit'], defaultParams: { freqGhz: 7.2, kappaMhz: 2.5 }, colorHex: 0x22d3ee, size: [0.64, 0.14, 0.26] },
    { kind: 'photonic_mzi', label: 'Photonic MZI Shifter', category: 'photonic', defaultNodes: ['in0', 'in1', 'out0', 'out1'], defaultParams: { thetaRad: 1.57, lossDb: 0.3 }, colorHex: 0x818cf8, size: [0.68, 0.16, 0.36] },
    { kind: 'neutral_atom', label: 'Optical Tweezer Qubit', category: 'atom', defaultNodes: ['rydberg', 'trap'], defaultParams: { rabiMhz: 1.5, spacingUm: 4.0 }, colorHex: 0x34d399, size: [0.42, 0.24, 0.42] },
    { kind: 'custom_qubit', label: 'Custom Quantum Element', category: 'custom', defaultNodes: ['ctrl', 'out'], defaultParams: { freqGhz: 4.9, t1Us: 100 }, colorHex: 0xe879f9, size: [0.56, 0.22, 0.48] },
  ],
};

export function isScratchpadWorkspace(ws) {
  return SCRATCHPAD_WORKSPACES.includes(ws);
}

export function createEmptyWorkspaceScratchpad() {
  return { components: [], wires: [] };
}

export function createEmptyScratchpadMap() {
  return {
    silicon: createEmptyWorkspaceScratchpad(),
    logic: createEmptyWorkspaceScratchpad(),
    soc: createEmptyWorkspaceScratchpad(),
    board: createEmptyWorkspaceScratchpad(),
    quantum: createEmptyWorkspaceScratchpad(),
  };
}

export function getCatalogForWorkspace(workspace) {
  return SCRATCHPAD_CATALOG[workspace] || SCRATCHPAD_CATALOG.silicon;
}

export function lookupCatalogEntry(workspace, kind) {
  const list = getCatalogForWorkspace(workspace);
  const exact = list.find((e) => e.kind === kind);
  if (exact) return exact;
  for (const ws of SCRATCHPAD_WORKSPACES) {
    const hit = SCRATCHPAD_CATALOG[ws].find((e) => e.kind === kind);
    if (hit) return hit;
  }
  return {
    kind: String(kind || 'custom_part'),
    label: String(kind || 'Custom Component'),
    category: 'custom',
    defaultNodes: ['in', 'out'],
    defaultParams: {},
    colorHex: 0xa855f7,
    size: [0.52, 0.2, 0.38],
  };
}

export function snapCoord(value, step = SCRATCHPAD_GRID_STEP) {
  if (typeof value !== 'number' || !Number.isFinite(value)) return 0;
  return Math.round(value / step) * step;
}

/**
 * Sanitize an arbitrary user string into an .eplab schema-compliant component id
 * matching ^[a-z0-9_\-]+$.
 */
export function sanitizeComponentId(raw, fallback = 'part') {
  const base = String(raw || fallback)
    .toLowerCase()
    .replace(/[^a-z0-9_\-]+/g, '_')
    .replace(/^_+|_+$/g, '');
  return base.length > 0 ? base.slice(0, 48) : fallback;
}

export function nextUniqueComponentId(existingComponents, kind) {
  const prefix = sanitizeComponentId(kind, 'part');
  const used = new Set((existingComponents || []).map((c) => c.id));
  let idx = (existingComponents || []).length;
  while (used.has(`${prefix}_${idx}`)) idx++;
  return `${prefix}_${idx}`;
}

export function createScratchpadComponent(workspace, kind, opts = {}) {
  const entry = lookupCatalogEntry(workspace, kind);
  const existing = Array.isArray(opts.existingComponents) ? opts.existingComponents : [];
  const cleanKind = sanitizeComponentId(kind, entry.kind);
  const id = opts.id ? sanitizeComponentId(opts.id, cleanKind) : nextUniqueComponentId(existing, cleanKind);
  const n = existing.length;
  const rawPos = Array.isArray(opts.position) && opts.position.length >= 2
    ? opts.position
    : [(n % 4) * 0.7, Math.floor(n / 4) * 0.7];
  const position = [snapCoord(Number(rawPos[0])), snapCoord(Number(rawPos[1]))];
  const nodes = Array.isArray(opts.nodes) && opts.nodes.length > 0
    ? opts.nodes.map((s) => String(s).trim()).filter((s) => s.length > 0)
    : [...entry.defaultNodes];
  const params = opts.params && typeof opts.params === 'object' && !Array.isArray(opts.params)
    ? { ...entry.defaultParams, ...opts.params }
    : { ...entry.defaultParams };
  const label = typeof opts.label === 'string' && opts.label.trim().length > 0
    ? opts.label.trim()
    : entry.label;
  return {
    id,
    kind: cleanKind,
    label,
    params,
    nodes,
    position,
  };
}

export function placeScratchpadComponent(wsState, component) {
  const comps = Array.isArray(wsState?.components) ? wsState.components : [];
  const wires = Array.isArray(wsState?.wires) ? wsState.wires : [];
  if (!component || typeof component.id !== 'string' || !/^[a-z0-9_\-]+$/.test(component.id)) {
    throw new Error(`Invalid component id: ${String(component?.id)}`);
  }
  if (comps.some((c) => c.id === component.id)) {
    throw new Error(`Duplicate component id: ${component.id}`);
  }
  if (!Array.isArray(component.position) || component.position.length < 2 || !Number.isFinite(component.position[0]) || !Number.isFinite(component.position[1])) {
    throw new Error(`Invalid component position for ${component.id}`);
  }
  return {
    components: [...comps, { ...component, nodes: [...(component.nodes || [])], params: { ...(component.params || {}) }, position: [component.position[0], component.position[1]] }],
    wires: [...wires],
  };
}

export function updateScratchpadComponent(wsState, id, patch) {
  const comps = Array.isArray(wsState?.components) ? wsState.components : [];
  const wires = Array.isArray(wsState?.wires) ? wsState.wires : [];
  const idx = comps.findIndex((c) => c.id === id);
  if (idx < 0) throw new Error(`Component not found: ${id}`);
  const prev = comps[idx];
  const next = {
    ...prev,
    ...(patch.kind !== undefined ? { kind: sanitizeComponentId(patch.kind, prev.kind) } : {}),
    ...(patch.label !== undefined ? { label: String(patch.label) } : {}),
    ...(patch.nodes !== undefined
      ? { nodes: Array.isArray(patch.nodes) ? patch.nodes.map((s) => String(s).trim()).filter((s) => s.length > 0) : prev.nodes }
      : {}),
    ...(patch.params !== undefined && patch.params && typeof patch.params === 'object' && !Array.isArray(patch.params)
      ? { params: { ...patch.params } }
      : {}),
    ...(patch.position !== undefined && Array.isArray(patch.position) && patch.position.length >= 2 && Number.isFinite(patch.position[0]) && Number.isFinite(patch.position[1])
      ? { position: [snapCoord(patch.position[0]), snapCoord(patch.position[1])] }
      : {}),
  };
  const updated = comps.slice();
  updated[idx] = next;
  return { components: updated, wires: [...wires] };
}

export function deleteScratchpadComponent(wsState, id) {
  const comps = Array.isArray(wsState?.components) ? wsState.components : [];
  const wires = Array.isArray(wsState?.wires) ? wsState.wires : [];
  return {
    components: comps.filter((c) => c.id !== id),
    wires: wires.filter((w) => w.from !== id && w.to !== id),
  };
}

export function connectScratchpadWire(wsState, fromId, toId) {
  const comps = Array.isArray(wsState?.components) ? wsState.components : [];
  const wires = Array.isArray(wsState?.wires) ? wsState.wires : [];
  if (!fromId || !toId || fromId === toId) {
    throw new Error('Wire endpoints must be two distinct component ids');
  }
  const hasFrom = comps.some((c) => c.id === fromId);
  const hasTo = comps.some((c) => c.id === toId);
  if (!hasFrom || !hasTo) {
    throw new Error(`Wire references missing component (${fromId} -> ${toId})`);
  }
  const exists = wires.some(
    (w) => (w.from === fromId && w.to === toId) || (w.from === toId && w.to === fromId)
  );
  if (exists) {
    return { components: [...comps], wires: [...wires] };
  }
  return {
    components: [...comps],
    wires: [...wires, { from: fromId, to: toId }],
  };
}

export function disconnectScratchpadWire(wsState, fromId, toId) {
  const comps = Array.isArray(wsState?.components) ? wsState.components : [];
  const wires = Array.isArray(wsState?.wires) ? wsState.wires : [];
  return {
    components: [...comps],
    wires: wires.filter((w) => !(w.from === fromId && w.to === toId)),
  };
}

export function summarizeScratchpad(wsState) {
  const comps = Array.isArray(wsState?.components) ? wsState.components : [];
  const wires = Array.isArray(wsState?.wires) ? wsState.wires : [];
  const wiredIds = new Set();
  for (const w of wires) {
    wiredIds.add(w.from);
    wiredIds.add(w.to);
  }
  const nodeSet = new Set();
  for (const c of comps) {
    for (const n of c.nodes || []) nodeSet.add(n);
  }
  return {
    componentCount: comps.length,
    wireCount: wires.length,
    uniqueNodes: Array.from(nodeSet),
    unconnectedIds: comps.filter((c) => !wiredIds.has(c.id)).map((c) => c.id),
  };
}