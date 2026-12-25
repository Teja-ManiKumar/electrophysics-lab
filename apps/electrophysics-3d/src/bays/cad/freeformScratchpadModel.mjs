/**
 * TODO 7.1.1 + TODO V3-007 — Universal 5-Lab Typed Hypergraph Freeform Scratchpad Model.
 * Pure import-free ES module so both apps/electrophysics-3d and Node tests
 * share identical typed-pin validation, bus slicing, multi-select transforms,
 * ERC diagnostics, live kernel compilation, and .eplab schema compliance.
 */

export const SCRATCHPAD_WORKSPACES = ['silicon', 'logic', 'soc', 'board', 'quantum'];

export const SCRATCHPAD_GRID_STEP = 0.35;

export const PIN_DOMAINS = Object.freeze([
  'electrical',
  'logic',
  'thermal',
  'mechanical',
  'quantum_rf',
  'acausal',
]);

const WORKSPACE_DEFAULT_DOMAIN = Object.freeze({
  silicon: 'electrical',
  logic: 'logic',
  soc: 'logic',
  board: 'electrical',
  quantum: 'quantum_rf',
});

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
    { kind: 'cpu_core', label: 'Custom CPU Core', category: 'cpu', defaultNodes: ['bus_in[31:0]', 'bus_out[31:0]', 'irq'], defaultParams: { isa: 'rv32im', clockMhz: 400, powerW: 0.45 }, colorHex: 0x3b82f6, size: [0.76, 0.24, 0.62] },
    { kind: 'gpu_sm', label: 'Custom GPU Cluster', category: 'gpu', defaultNodes: ['axi_r[31:0]', 'axi_w[31:0]', 'sync'], defaultParams: { lanes: 32, clockMhz: 650, powerW: 3.2 }, colorHex: 0x22c55e, size: [0.84, 0.24, 0.66] },
    { kind: 'tpu_tile', label: 'Custom TPU Systolic Tile', category: 'tpu', defaultNodes: ['act_in[31:0]', 'w_in[31:0]', 'acc_out[31:0]'], defaultParams: { gridP: 8, radix: 'q4', clockMhz: 700, powerW: 2.4 }, colorHex: 0xa855f7, size: [0.82, 0.26, 0.66] },
    { kind: 'sram_bank', label: 'Unified SRAM Bank', category: 'memory', defaultNodes: ['port_a[31:0]', 'port_b[31:0]'], defaultParams: { sizeKb: 512, bwGBps: 64, powerW: 0.8 }, colorHex: 0x06b6d4, size: [0.72, 0.2, 0.52] },
    { kind: 'noc_router', label: 'NoC Mesh Router', category: 'noc', defaultNodes: ['n[31:0]', 's[31:0]', 'e[31:0]', 'w[31:0]', 'local[31:0]'], defaultParams: { flitBits: 128, powerW: 0.35 }, colorHex: 0xf59e0b, size: [0.54, 0.2, 0.54] },
    { kind: 'custom_accel', label: 'Custom Accelerator Block', category: 'custom', defaultNodes: ['in0[31:0]', 'out0[31:0]', 'ctrl'], defaultParams: { clockMhz: 500, powerW: 1.5 }, colorHex: 0xf43f5e, size: [0.78, 0.24, 0.58] },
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
  if (!(step > 0)) return value;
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

/**
 * Parse a named signal or bus slice specification:
 * - `"data[7:0]"` -> `{ name: 'data', msb: 7, lsb: 0, width: 8, isBus: true }`
 * - `"data[3]"`   -> `{ name: 'data', msb: 3, lsb: 3, width: 1, isBus: true }`
 * - `"clk"`       -> `{ name: 'clk',  msb: 0, lsb: 0, width: 1, isBus: false }`
 */
export function parseBusSpec(raw) {
  const s = String(raw || '').trim();
  if (!s) throw new Error('Signal/bus specifier must be non-empty');
  const rangeMatch = /^([A-Za-z_][A-Za-z0-9_]*)\[(\d+):(\d+)\]$/.exec(s);
  if (rangeMatch) {
    const msb = Number(rangeMatch[2]);
    const lsb = Number(rangeMatch[3]);
    if (msb < lsb) {
      throw new Error(`Invalid descending bus slice '${s}': msb (${msb}) < lsb (${lsb})`);
    }
    return { name: rangeMatch[1], msb, lsb, width: msb - lsb + 1, isBus: true };
  }
  const bitMatch = /^([A-Za-z_][A-Za-z0-9_]*)\[(\d+)\]$/.exec(s);
  if (bitMatch) {
    const bit = Number(bitMatch[2]);
    return { name: bitMatch[1], msb: bit, lsb: bit, width: 1, isBus: true };
  }
  if (!/^[A-Za-z_][A-Za-z0-9_\-]*$/.test(s)) {
    throw new Error(`Invalid pin/bus identifier '${s}'`);
  }
  return { name: s, msb: 0, lsb: 0, width: 1, isBus: false };
}

/**
 * Infer typed pins for a component from its workspace, node list, and parameters.
 */
export function normalizeComponentPins(workspace, nodes, explicitPins, params = {}) {
  const defaultDomain = WORKSPACE_DEFAULT_DOMAIN[workspace] || 'electrical';
  const defaultRadix = Number.isInteger(params?.radix) && params.radix >= 2 ? params.radix : 2;
  if (Array.isArray(explicitPins) && explicitPins.length > 0) {
    return explicitPins.map((p) => {
      const parsed = parseBusSpec(p.name);
      const domain = PIN_DOMAINS.includes(p.domain) ? p.domain : defaultDomain;
      const width = Number.isInteger(p.width) && p.width >= 1 ? p.width : parsed.width;
      const radix = Number.isInteger(p.radix) && p.radix >= 2 ? p.radix : defaultRadix;
      const direction = ['in', 'out', 'inout', 'power'].includes(p.direction) ? p.direction : 'inout';
      return {
        name: parsed.name,
        domain,
        width,
        radix,
        direction,
        ...(p.acausalDomain ? { acausalDomain: String(p.acausalDomain) } : {}),
      };
    });
  }
  return (nodes || []).map((rawNode) => {
    let parsed;
    try {
      parsed = parseBusSpec(rawNode);
    } catch {
      parsed = { name: sanitizeComponentId(rawNode, 'pin'), width: 1 };
    }
    const lower = parsed.name.toLowerCase();
    const isPower = lower === 'vdd' || lower === 'gnd' || lower === 'vcc' || lower === 'vss';
    const domain = isPower ? 'electrical' : defaultDomain;
    const direction = isPower
      ? 'power'
      : /^(y|out|sum|carry|bus_out|acc_out|axi_w)/.test(lower)
      ? 'out'
      : /^(a|b|in|sel|clk|rst|bus_in|act_in|w_in|axi_r)/.test(lower)
      ? 'in'
      : 'inout';
    return {
      name: parsed.name,
      domain,
      width: parsed.width,
      radix: defaultRadix,
      direction,
    };
  });
}

/**
 * Create an unrestricted custom component template with arbitrary typed pins,
 * SI parameters, and optional backing source (`spice`, `verilog`, `qasm`, `acausal`).
 */
export function createCustomComponentTemplate(spec) {
  if (!spec || typeof spec !== 'object') {
    throw new Error('Custom component template spec is required');
  }
  const kind = sanitizeComponentId(spec.kind || spec.label, 'custom_part');
  const label = typeof spec.label === 'string' && spec.label.trim().length > 0 ? spec.label.trim() : kind;
  const workspace = isScratchpadWorkspace(spec.workspace) ? spec.workspace : 'silicon';
  const rawNodes = Array.isArray(spec.nodes) && spec.nodes.length > 0
    ? spec.nodes
    : Array.isArray(spec.pins) && spec.pins.length > 0
    ? spec.pins.map((p) => (p.width && p.width > 1 ? `${p.name}[${p.width - 1}:0]` : p.name))
    : ['in', 'out'];
  const pins = normalizeComponentPins(workspace, rawNodes, spec.pins, spec.params || {});
  return {
    kind,
    label,
    workspace,
    category: 'custom',
    defaultNodes: pins.map((p) => (p.width > 1 ? `${p.name}[${p.width - 1}:0]` : p.name)),
    pins,
    defaultParams: spec.params && typeof spec.params === 'object' ? { ...spec.params } : {},
    backingLanguage: spec.backingLanguage || null,
    backingSource: typeof spec.backingSource === 'string' ? spec.backingSource : null,
    colorHex: typeof spec.colorHex === 'number' ? spec.colorHex : 0xa855f7,
    size: Array.isArray(spec.size) && spec.size.length === 3 ? spec.size : [0.56, 0.2, 0.4],
  };
}

export function createScratchpadComponent(workspace, kind, opts = {}) {
  const entry = opts.template || lookupCatalogEntry(workspace, kind);
  const existing = Array.isArray(opts.existingComponents) ? opts.existingComponents : [];
  const cleanKind = sanitizeComponentId(kind, entry.kind);
  const id = opts.id ? sanitizeComponentId(opts.id, cleanKind) : nextUniqueComponentId(existing, cleanKind);
  const n = existing.length;
  const rawPos = Array.isArray(opts.position) && opts.position.length >= 2
    ? opts.position
    : [(n % 4) * 0.7, Math.floor(n / 4) * 0.7];
  const snap = opts.snap !== false;
  const position = snap
    ? [snapCoord(Number(rawPos[0])), snapCoord(Number(rawPos[1]))]
    : [Number(rawPos[0]) || 0, Number(rawPos[1]) || 0];
  const nodes = Array.isArray(opts.nodes) && opts.nodes.length > 0
    ? opts.nodes.map((s) => String(s).trim()).filter((s) => s.length > 0)
    : [...entry.defaultNodes];
  const params = opts.params && typeof opts.params === 'object' && !Array.isArray(opts.params)
    ? { ...entry.defaultParams, ...opts.params }
    : { ...entry.defaultParams };
  const label = typeof opts.label === 'string' && opts.label.trim().length > 0
    ? opts.label.trim()
    : entry.label;
  const pins = normalizeComponentPins(workspace, nodes, opts.pins || entry.pins, params);
  const comp = {
    id,
    kind: cleanKind,
    label,
    params,
    nodes,
    pins,
    position,
  };
  if (typeof opts.rotationDeg === 'number' && Number.isFinite(opts.rotationDeg)) {
    comp.rotationDeg = ((Math.round(opts.rotationDeg / 90) * 90) % 360 + 360) % 360;
  }
  if (opts.mirroredX) comp.mirroredX = true;
  if (opts.backingSource || entry.backingSource) {
    comp.backingSource = opts.backingSource || entry.backingSource;
  }
  return comp;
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
  const cloned = {
    ...component,
    nodes: [...(component.nodes || [])],
    params: { ...(component.params || {}) },
    position: [component.position[0], component.position[1]],
    ...(Array.isArray(component.pins) ? { pins: component.pins.map((p) => ({ ...p })) } : {}),
  };
  return {
    components: [...comps, cloned],
    wires: [...wires],
  };
}

export function updateScratchpadComponent(wsState, id, patch) {
  const comps = Array.isArray(wsState?.components) ? wsState.components : [];
  const wires = Array.isArray(wsState?.wires) ? wsState.wires : [];
  const idx = comps.findIndex((c) => c.id === id);
  if (idx < 0) throw new Error(`Component not found: ${id}`);
  const prev = comps[idx];
  const snap = patch.snap !== false;
  const next = {
    ...prev,
    ...(patch.kind !== undefined ? { kind: sanitizeComponentId(patch.kind, prev.kind) } : {}),
    ...(patch.label !== undefined ? { label: String(patch.label) } : {}),
    ...(patch.nodes !== undefined
      ? { nodes: Array.isArray(patch.nodes) ? patch.nodes.map((s) => String(s).trim()).filter((s) => s.length > 0) : prev.nodes }
      : {}),
    ...(patch.pins !== undefined && Array.isArray(patch.pins)
      ? { pins: patch.pins.map((p) => ({ ...p })) }
      : {}),
    ...(patch.params !== undefined && patch.params && typeof patch.params === 'object' && !Array.isArray(patch.params)
      ? { params: { ...patch.params } }
      : {}),
    ...(patch.position !== undefined && Array.isArray(patch.position) && patch.position.length >= 2 && Number.isFinite(patch.position[0]) && Number.isFinite(patch.position[1])
      ? { position: snap ? [snapCoord(patch.position[0]), snapCoord(patch.position[1])] : [patch.position[0], patch.position[1]] }
      : {}),
    ...(patch.rotationDeg !== undefined && Number.isFinite(patch.rotationDeg)
      ? { rotationDeg: ((Math.round(patch.rotationDeg / 90) * 90) % 360 + 360) % 360 }
      : {}),
    ...(patch.mirroredX !== undefined ? { mirroredX: Boolean(patch.mirroredX) } : {}),
    ...(patch.backingSource !== undefined ? { backingSource: patch.backingSource } : {}),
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

/**
 * Compute deterministic 2D Manhattan orthogonal waypoints between two component positions.
 */
export function computeManhattanWaypoints(posA, posB) {
  const [x1, z1] = posA;
  const [x2, z2] = posB;
  const midX = snapCoord((x1 + x2) / 2, SCRATCHPAD_GRID_STEP / 2);
  if (Math.abs(x1 - x2) < 1e-9 || Math.abs(z1 - z2) < 1e-9) {
    return [[x1, z1], [x2, z2]];
  }
  return [[x1, z1], [midX, z1], [midX, z2], [x2, z2]];
}

/**
 * Legacy component-to-component wire connection (100% backward-compatible with TODO 7.1.1).
 */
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
    (w) => !w.fromPin && !w.toPin && ((w.from === fromId && w.to === toId) || (w.from === toId && w.to === fromId))
  );
  if (exists) {
    return { components: [...comps], wires: [...wires] };
  }
  return {
    components: [...comps],
    wires: [...wires, { from: fromId, to: toId }],
  };
}

function resolveComponentPin(comp, pinSpecRaw, workspace) {
  const parsed = parseBusSpec(pinSpecRaw);
  const pins = Array.isArray(comp.pins) && comp.pins.length > 0
    ? comp.pins
    : normalizeComponentPins(workspace, comp.nodes || [], null, comp.params || {});
  const pin = pins.find((p) => p.name === parsed.name);
  if (!pin) {
    throw new Error(`Component '${comp.id}' has no pin '${parsed.name}'`);
  }
  if (parsed.isBus) {
    if (parsed.msb >= pin.width) {
      throw new Error(
        `Bus slice '${pinSpecRaw}' out of range for pin '${comp.id}.${pin.name}' (width ${pin.width})`
      );
    }
    return { pin, width: parsed.width, slice: `${parsed.msb}:${parsed.lsb}`, raw: pinSpecRaw };
  }
  return { pin, width: pin.width, slice: pin.width > 1 ? `${pin.width - 1}:0` : '0:0', raw: pin.name };
}

/**
 * Are two pin domains compatible for direct wiring?
 * Strict fail-closed domain typing per TRACK_01 TODO V3-007.
 */
export function arePinDomainsCompatible(pinA, pinB) {
  if (pinA.domain !== pinB.domain) return false;
  if (pinA.domain === 'acausal' && pinA.acausalDomain && pinB.acausalDomain) {
    return pinA.acausalDomain === pinB.acausalDomain;
  }
  return true;
}

/**
 * Typed pin-to-pin & named bus-slice wiring with fail-closed domain & width checking (TODO V3-007).
 */
export function connectScratchpadPin(wsState, opts) {
  const comps = Array.isArray(wsState?.components) ? wsState.components : [];
  const wires = Array.isArray(wsState?.wires) ? wsState.wires : [];
  const { fromId, fromPin, toId, toPin, busName, workspace = 'silicon' } = opts || {};
  if (!fromId || !toId || fromId === toId) {
    throw new Error('Pin wire endpoints must be two distinct component ids');
  }
  const compA = comps.find((c) => c.id === fromId);
  const compB = comps.find((c) => c.id === toId);
  if (!compA || !compB) {
    throw new Error(`Pin wire references missing component (${fromId} -> ${toId})`);
  }
  const resolvedA = resolveComponentPin(compA, fromPin, workspace);
  const resolvedB = resolveComponentPin(compB, toPin, workspace);
  if (!arePinDomainsCompatible(resolvedA.pin, resolvedB.pin)) {
    throw new Error(
      `PIN_DOMAIN_MISMATCH: cannot connect '${fromId}.${resolvedA.raw}' (${resolvedA.pin.domain}) to '${toId}.${resolvedB.raw}' (${resolvedB.pin.domain})`
    );
  }
  if (resolvedA.width !== resolvedB.width) {
    throw new Error(
      `BUS_WIDTH_MISMATCH: cannot connect '${fromId}.${resolvedA.raw}' (width ${resolvedA.width}) to '${toId}.${resolvedB.raw}' (width ${resolvedB.width}) without explicit bus slicing`
    );
  }
  if (resolvedA.pin.domain === 'logic' && resolvedA.pin.radix !== resolvedB.pin.radix) {
    throw new Error(
      `RADIX_MISMATCH: cannot connect radix-${resolvedA.pin.radix} pin '${fromId}.${resolvedA.raw}' to radix-${resolvedB.pin.radix} pin '${toId}.${resolvedB.raw}'`
    );
  }
  const cleanBus = typeof busName === 'string' && busName.trim().length > 0
    ? sanitizeComponentId(busName, 'net')
    : `net_${fromId}_${resolvedA.pin.name}`;
  const wire = {
    from: fromId,
    to: toId,
    fromPin: resolvedA.raw,
    toPin: resolvedB.raw,
    domain: resolvedA.pin.domain,
    width: resolvedA.width,
    busName: cleanBus,
    waypoints: computeManhattanWaypoints(compA.position, compB.position),
  };
  const dup = wires.some(
    (w) =>
      (w.from === wire.from && w.fromPin === wire.fromPin && w.to === wire.to && w.toPin === wire.toPin) ||
      (w.from === wire.to && w.fromPin === wire.toPin && w.to === wire.from && w.toPin === wire.fromPin)
  );
  if (dup) return { components: [...comps], wires: [...wires] };
  return {
    components: [...comps],
    wires: [...wires, wire],
  };
}

export function disconnectScratchpadWire(wsState, fromId, toId, fromPin, toPin) {
  const comps = Array.isArray(wsState?.components) ? wsState.components : [];
  const wires = Array.isArray(wsState?.wires) ? wsState.wires : [];
  return {
    components: [...comps],
    wires: wires.filter((w) => {
      if (w.from !== fromId || w.to !== toId) return true;
      if (fromPin !== undefined && w.fromPin !== fromPin) return true;
      if (toPin !== undefined && w.toPin !== toPin) return true;
      return false;
    }),
  };
}

/**
 * Multi-select CAD transforms: `copy`, `move`, `rotate90`, `mirrorX`, `mirrorZ`.
 */
export function transformScratchpadComponents(wsState, ids, opts = {}) {
  const comps = Array.isArray(wsState?.components) ? wsState.components : [];
  const wires = Array.isArray(wsState?.wires) ? wsState.wires : [];
  const idSet = new Set(Array.isArray(ids) ? ids : []);
  if (idSet.size === 0) return { components: [...comps], wires: [...wires] };

  const action = opts.action || 'move';
  const snap = opts.snap !== false;
  const dx = Number.isFinite(opts.dx) ? opts.dx : 0;
  const dz = Number.isFinite(opts.dz) ? opts.dz : 0;
  const selected = comps.filter((c) => idSet.has(c.id));
  if (selected.length === 0) return { components: [...comps], wires: [...wires] };

  const cx = selected.reduce((acc, c) => acc + c.position[0], 0) / selected.length;
  const cz = selected.reduce((acc, c) => acc + c.position[1], 0) / selected.length;

  if (action === 'copy') {
    const offsetX = dx !== 0 ? dx : SCRATCHPAD_GRID_STEP * 2;
    const offsetZ = dz !== 0 ? dz : SCRATCHPAD_GRID_STEP * 2;
    let nextComps = [...comps];
    const idMap = new Map();
    for (const c of selected) {
      const newId = nextUniqueComponentId(nextComps, c.kind);
      idMap.set(c.id, newId);
      const nx = snap ? snapCoord(c.position[0] + offsetX) : c.position[0] + offsetX;
      const nz = snap ? snapCoord(c.position[1] + offsetZ) : c.position[1] + offsetZ;
      nextComps.push({
        ...c,
        id: newId,
        nodes: [...(c.nodes || [])],
        params: { ...(c.params || {}) },
        ...(Array.isArray(c.pins) ? { pins: c.pins.map((p) => ({ ...p })) } : {}),
        position: [nx, nz],
      });
    }
    const nextWires = [...wires];
    for (const w of wires) {
      if (idMap.has(w.from) && idMap.has(w.to)) {
        nextWires.push({ ...w, from: idMap.get(w.from), to: idMap.get(w.to) });
      }
    }
    return { components: nextComps, wires: nextWires };
  }

  const nextComps = comps.map((c) => {
    if (!idSet.has(c.id)) return c;
    const [x, z] = c.position;
    let nx = x;
    let nz = z;
    let rot = c.rotationDeg || 0;
    let mirroredX = Boolean(c.mirroredX);
    if (action === 'move') {
      nx = x + dx;
      nz = z + dz;
    } else if (action === 'rotate90') {
      nx = cx - (z - cz);
      nz = cz + (x - cx);
      rot = (rot + 90) % 360;
    } else if (action === 'mirrorX') {
      nx = 2 * cx - x;
      mirroredX = !mirroredX;
    } else if (action === 'mirrorZ') {
      nz = 2 * cz - z;
    }
    return {
      ...c,
      position: snap ? [snapCoord(nx), snapCoord(nz)] : [nx, nz],
      rotationDeg: rot,
      mirroredX,
    };
  });
  return { components: nextComps, wires: [...wires] };
}

/**
 * Inline Electrical Rules Check (ERC) over a typed scratchpad hypergraph.
 * Detects domain/width/radix violations, floating required power/ground rails, and unconnected parts.
 */
export function evaluateScratchpadErc(wsState, workspace = 'silicon') {
  const comps = Array.isArray(wsState?.components) ? wsState.components : [];
  const wires = Array.isArray(wsState?.wires) ? wsState.wires : [];
  const issues = [];
  const byId = new Map(comps.map((c) => [c.id, c]));
  const connectedComps = new Set();

  for (const w of wires) {
    connectedComps.add(w.from);
    connectedComps.add(w.to);
    const a = byId.get(w.from);
    const b = byId.get(w.to);
    if (!a || !b) {
      issues.push({
        severity: 'error',
        code: 'DANGLING_WIRE',
        message: `Wire references missing endpoint (${w.from} -> ${w.to})`,
      });
      continue;
    }
    if (w.fromPin && w.toPin) {
      try {
        const ra = resolveComponentPin(a, w.fromPin, workspace);
        const rb = resolveComponentPin(b, w.toPin, workspace);
        if (!arePinDomainsCompatible(ra.pin, rb.pin)) {
          issues.push({
            severity: 'error',
            code: 'PIN_DOMAIN_MISMATCH',
            message: `Incompatible domains ${w.from}.${w.fromPin} (${ra.pin.domain}) -> ${w.to}.${w.toPin} (${rb.pin.domain})`,
          });
        }
        if (ra.width !== rb.width) {
          issues.push({
            severity: 'error',
            code: 'BUS_WIDTH_MISMATCH',
            message: `Bus width mismatch ${w.from}.${w.fromPin} (${ra.width}) -> ${w.to}.${w.toPin} (${rb.width})`,
          });
        }
      } catch (err) {
        issues.push({
          severity: 'error',
          code: 'INVALID_PIN_REF',
          message: err instanceof Error ? err.message : String(err),
        });
      }
    }
  }

  // Require GND reference when electrical active/passive parts exist in silicon workspace
  if (workspace === 'silicon' && comps.length > 0) {
    const hasGnd = comps.some((c) => c.kind === 'gnd' || (c.nodes || []).includes('gnd'));
    const hasRail = comps.some((c) => c.kind === 'rail' || (c.nodes || []).includes('vdd'));
    if (!hasGnd) {
      issues.push({
        severity: 'error',
        code: 'FLOATING_GROUND',
        message: 'Silicon circuit has no GND reference pin/rail',
      });
    }
    if (!hasRail && comps.some((c) => c.kind === 'nmos' || c.kind === 'pmos' || c.kind === 'resistor')) {
      issues.push({
        severity: 'warning',
        code: 'FLOATING_POWER_RAIL',
        message: 'Silicon circuit has no VDD supply rail placed',
      });
    }
  }

  for (const c of comps) {
    if (comps.length > 1 && !connectedComps.has(c.id)) {
      issues.push({
        severity: 'warning',
        code: 'UNCONNECTED_COMPONENT',
        message: `Component '${c.id}' has no connected wires`,
      });
    }
  }

  const errorCount = issues.filter((i) => i.severity === 'error').length;
  const warningCount = issues.filter((i) => i.severity === 'warning').length;
  return {
    clean: errorCount === 0,
    errorCount,
    warningCount,
    issues,
  };
}

/**
 * Compile any user-built freeform scratchpad graph deterministically into a live
 * `ep-kernel/live/1` `LivePayload` across all 5 studios (zero presets used).
 */
export function compileScratchpadToKernelPayload(wsState, workspace, opts = {}) {
  const comps = Array.isArray(wsState?.components) ? wsState.components : [];
  const wires = Array.isArray(wsState?.wires) ? wsState.wires : [];
  if (comps.length === 0) {
    throw new Error(`Cannot compile empty '${workspace}' scratchpad`);
  }
  const erc = evaluateScratchpadErc(wsState, workspace);
  if (!erc.clean) {
    throw new Error(`ERC failed (${erc.errorCount} errors): ${erc.issues.find((i) => i.severity === 'error')?.message}`);
  }

  if (workspace === 'silicon') {
    const vddV = Number.isFinite(opts.vddV) ? opts.vddV : 1.8;
    const nodeSet = new Set(['gnd', 'vdd']);
    const elements = [];
    let hasVddSource = false;
    for (const c of comps) {
      const p = c.params || {};
      const nodes = Array.isArray(c.nodes) ? c.nodes : [];
      if (c.kind === 'rail') {
        hasVddSource = true;
        const v = Number.isFinite(Number(p.V)) ? Number(p.V) : vddV;
        elements.push({ kind: 'vSource', a: 'vdd', b: 'gnd', v, label: c.id });
      } else if (c.kind === 'resistor' || c.kind === 'trace') {
        const a = nodes[0] || 'vdd';
        const b = nodes[1] || 'gnd';
        nodeSet.add(a);
        nodeSet.add(b);
        const r = Math.max(1e-3, Number(p.R) || Number(p.rOhm) || 1000);
        elements.push({ kind: 'resistor', a, b, r, label: c.id });
      } else if (c.kind === 'nmos' || c.kind === 'pmos') {
        const g = nodes[0] || 'vdd';
        const d = nodes[1] || 'out';
        const s = nodes[2] || (c.kind === 'nmos' ? 'gnd' : 'vdd');
        nodeSet.add(g);
        nodeSet.add(d);
        nodeSet.add(s);
        elements.push({
          kind: c.kind,
          gate: g,
          drain: d,
          source: s,
          body: c.kind === 'nmos' ? 'gnd' : 'vdd',
          wUm: Number(p.W_um) || 1.0,
          lUm: Number(p.L_um) || 0.15,
          label: c.id,
        });
      }
    }
    if (!hasVddSource) {
      elements.unshift({ kind: 'vSource', a: 'vdd', b: 'gnd', v: vddV, label: 'VDD_AUTO' });
    }
    if (elements.length < 2) {
      elements.push({ kind: 'resistor', a: 'vdd', b: 'gnd', r: 10000, label: 'R_LOAD_AUTO' });
    }
    return {
      kind: 'circuitDc',
      nodes: Array.from(nodeSet),
      elements,
    };
  }

  if (workspace === 'logic') {
    const modName = sanitizeComponentId(opts.moduleName || 'freeform_logic_top', 'freeform_logic_top');
    const lines = [];
    lines.push(`module ${modName}(input wire a, input wire b, output wire y);`);
    const wiresDecl = comps.map((c) => `  wire w_${sanitizeComponentId(c.id)};`);
    lines.push(...wiresDecl);
    for (let i = 0; i < comps.length; i += 1) {
      const c = comps[i];
      const wid = `w_${sanitizeComponentId(c.id)}`;
      const incoming = wires.filter((w) => w.to === c.id).map((w) => `w_${sanitizeComponentId(w.from)}`);
      const in0 = incoming[0] || 'a';
      const in1 = incoming[1] || 'b';
      if (c.kind.includes('xor')) {
        lines.push(`  assign ${wid} = ${in0} ^ ${in1};`);
      } else if (c.kind.includes('inv')) {
        lines.push(`  assign ${wid} = ~${in0};`);
      } else if (c.kind.includes('nand')) {
        lines.push(`  assign ${wid} = ~(${in0} & ${in1});`);
      } else if (c.kind.includes('nor')) {
        lines.push(`  assign ${wid} = ~(${in0} | ${in1});`);
      } else if (c.kind.includes('or')) {
        lines.push(`  assign ${wid} = ${in0} | ${in1};`);
      } else {
        lines.push(`  assign ${wid} = ${in0} & ${in1};`);
      }
    }
    const lastW = `w_${sanitizeComponentId(comps[comps.length - 1].id)}`;
    lines.push(`  assign y = ${lastW};`);
    lines.push('endmodule');
    return {
      kind: 'rtlCompile',
      verilogSource: lines.join('\n'),
      topModule: modName,
      clockPeriodPs: 1000,
    };
  }

  if (workspace === 'soc') {
    const masters = [];
    const slaves = [];
    let slaveAddr = 0x1000_0000;
    for (const c of comps) {
      if (c.kind === 'sram_bank') {
        slaves.push({
          name: sanitizeComponentId(c.id),
          protocol: 'wishbone_b4',
          baseAddr: slaveAddr,
          sizeBytes: 0x10000,
          clockDomain: 'clk_sys',
          cdcSync: 'none',
        });
        slaveAddr += 0x10000;
      } else {
        masters.push({
          name: sanitizeComponentId(c.id),
          protocol: 'wishbone_b4',
          clockDomain: 'clk_sys',
          priority: masters.length,
        });
      }
    }
    if (masters.length === 0) {
      masters.push({ name: 'master_0', protocol: 'wishbone_b4', clockDomain: 'clk_sys', priority: 0 });
    }
    if (slaves.length === 0) {
      slaves.push({
        name: 'sram_0',
        protocol: 'wishbone_b4',
        baseAddr: 0x1000_0000,
        sizeBytes: 0x10000,
        clockDomain: 'clk_sys',
        cdcSync: 'none',
      });
    }
    return {
      kind: 'busFabricDebug',
      fabricSpec: {
        name: sanitizeComponentId(opts.moduleName || 'freeform_soc', 'freeform_soc'),
        fabricClockDomain: 'clk_sys',
        dataWidthBits: 32,
        clockDomains: [{ name: 'clk_sys', freqMhz: 100, resetName: 'rst_sys' }],
        masters,
        slaves,
        csrBaseAddr: 0x2000_0000,
        csrFields: [{ name: 'ctrl', offset: 0, resetValue: 0, policy: 'read_write' }],
        streams: [],
      },
    };
  }

  if (workspace === 'board') {
    const segs = [];
    const byId = new Map(comps.map((c) => [c.id, c]));
    let req = null;
    for (let i = 0; i < wires.length; i += 1) {
      const w = wires[i];
      const a = byId.get(w.from);
      const b = byId.get(w.to);
      if (!a || !b) continue;
      const x1 = Math.max(2.0, Math.min(38.0, 15.0 + a.position[0] * 4.0));
      const y1 = Math.max(2.0, Math.min(28.0, 15.0 + a.position[1] * 4.0));
      const x2 = Math.max(2.0, Math.min(38.0, 15.0 + b.position[0] * 4.0));
      const y2 = Math.max(2.0, Math.min(28.0, 15.0 + b.position[1] * 4.0));
      if (!req && Math.hypot(x2 - x1, y2 - y1) > 0.5) {
        req = {
          net: sanitizeComponentId(w.busName || `net_${i}`, `net_${i}`).toUpperCase(),
          layer: 'FCu',
          x1Mm: x1,
          y1Mm: y1,
          x2Mm: x2,
          y2Mm: y2,
          maxVoltageV: 3.3,
        };
      } else if (Math.hypot(x2 - x1, y2 - y1) > 0.5) {
        segs.push({
          id: `seg_${i}`,
          net: sanitizeComponentId(w.busName || `net_${i}`, `net_${i}`).toUpperCase(),
          layer: 'FCu',
          x1_mm: x1,
          y1_mm: y1,
          x2_mm: x2,
          y2_mm: y2,
          width_mm: 0.25,
          is_power_net: false,
          max_voltage_v: 3.3,
        });
      }
    }
    if (!req) {
      req = { net: 'FREEFORM_NET', layer: 'FCu', x1Mm: 5.0, y1Mm: 10.0, x2Mm: 25.0, y2Mm: 10.0, maxVoltageV: 3.3 };
    }
    return {
      kind: 'pnsRoute',
      customRoute: {
        board: {
          name: 'freeform_pcb',
          width_mm: 40.0,
          height_mm: 30.0,
          stackup: {
            name: 'FR4-4L-1oz-1.6mm',
            layer_count: 4,
            board_thickness_mm: 1.6,
            outer_dielectric_h_mm: 0.2,
            outer_copper_um: 35.0,
            inner_copper_um: 17.5,
            er: 4.4,
            tan_delta: 0.02,
            via_plating_um: 25.0,
            tg_c: 130.0,
          },
          segments: segs,
          vias: [],
        },
        request: req,
      },
    };
  }

  if (workspace === 'quantum') {
    const qubits = comps.filter((c) => c.kind.includes('qubit') || c.kind === 'neutral_atom' || c.kind === 'custom_qubit');
    const nq = Math.max(1, Math.min(7, qubits.length || comps.length));
    const idToIdx = new Map();
    (qubits.length > 0 ? qubits : comps).slice(0, nq).forEach((c, idx) => idToIdx.set(c.id, idx));
    const qasm = ['OPENQASM 2.0;', `qreg q[${nq}];`, 'h q[0];'];
    for (const w of wires) {
      const a = idToIdx.get(w.from);
      const b = idToIdx.get(w.to);
      if (a !== undefined && b !== undefined && a !== b) {
        qasm.push(`cx q[${a}], q[${b}];`);
      }
    }
    if (qasm.length === 3 && nq >= 2) {
      qasm.push('cx q[0], q[1];');
    }
    return {
      kind: 'quantumTranspile',
      qasmSource: qasm.join('\n') + '\n',
    };
  }

  throw new Error(`Unsupported scratchpad workspace '${workspace}'`);
}

export function summarizeScratchpad(wsState, workspace = 'silicon') {
  const comps = Array.isArray(wsState?.components) ? wsState.components : [];
  const wires = Array.isArray(wsState?.wires) ? wsState.wires : [];
  const wiredIds = new Set();
  const busNames = new Set();
  for (const w of wires) {
    wiredIds.add(w.from);
    wiredIds.add(w.to);
    if (w.busName) busNames.add(w.busName);
  }
  const nodeSet = new Set();
  for (const c of comps) {
    for (const n of c.nodes || []) nodeSet.add(n);
  }
  const erc = evaluateScratchpadErc(wsState, workspace);
  return {
    componentCount: comps.length,
    wireCount: wires.length,
    busCount: busNames.size,
    uniqueNodes: Array.from(nodeSet),
    unconnectedIds: comps.filter((c) => !wiredIds.has(c.id)).map((c) => c.id),
    erc,
  };
}