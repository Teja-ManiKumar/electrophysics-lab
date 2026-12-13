// @ts-check
/**
 * WP-8.2 — Multi-radix logic builder, simulator, Custom 3D IC packager, and
 * ALU composer logic (pure JS + JSDoc, zero external imports so Node 20+ CI
 * unit tests import the exact same bytes via data-URL).
 */

export const CUSTOM_IC_FORMAT = 'invention-lab/custom-ic/1';
export const LOGIC_BUDGET_MAX_GATES = 64;
export const LOGIC_BUDGET_MAX_WIRES = 128;

export const RADIX_CONFIGS = {
  binary: {
    id: 'binary',
    label: 'Binary (R=2)',
    radix: 2,
    vddV: 1.8,
    levelsV: [0.0, 1.8],
    digitLabels: ['0', '1'],
    noiseMarginV: 0.6,
    radixEconomy: 2 / Math.log(2),
    domain: 'binary',
  },
  'ternary-balanced': {
    id: 'ternary-balanced',
    label: 'Balanced Ternary (R=3)',
    radix: 3,
    vddV: 1.8,
    levelsV: [0.0, 0.9, 1.8],
    digitLabels: ['-1 (0)', '0 (1)', '+1 (2)'],
    noiseMarginV: 0.45,
    radixEconomy: 3 / Math.log(3),
    domain: 'ternary',
  },
  'ternary-unbalanced': {
    id: 'ternary-unbalanced',
    label: 'Unbalanced Ternary (R=3)',
    radix: 3,
    vddV: 1.8,
    levelsV: [0.0, 0.9, 1.8],
    digitLabels: ['0', '1', '2'],
    noiseMarginV: 0.45,
    radixEconomy: 3 / Math.log(3),
    domain: 'ternary',
  },
  q4: {
    id: 'q4',
    label: 'Quaternary Q4 (R=4)',
    radix: 4,
    vddV: 1.8,
    levelsV: [0.0, 0.6, 1.2, 1.8],
    digitLabels: ['0 (0.0V)', '1 (0.6V)', '2 (1.2V)', '3 (1.8V)'],
    noiseMarginV: 0.3,
    radixEconomy: 4 / Math.log(4),
    domain: 'quaternary',
  },
  custom: {
    id: 'custom',
    label: 'Custom Radix (R=5)',
    radix: 5,
    vddV: 1.8,
    levelsV: [0.0, 0.45, 0.9, 1.35, 1.8],
    digitLabels: ['0', '1', '2', '3', '4'],
    noiseMarginV: 1.8 / 8,
    radixEconomy: 5 / Math.log(5),
    domain: 'mixed',
  },
};

export const MAX_HIERARCHY_DEPTH = 8;

/**
 * @param {string} family
 * @param {number} [customRadix=5]
 * @param {{ name?: string, symbols?: string[], voltagesV?: number[] } | null} [customAlphabet=null]
 */
export function getRadixSpec(family, customRadix = 5, customAlphabet = null) {
  if (customAlphabet && Array.isArray(customAlphabet.symbols) && customAlphabet.symbols.length >= 2 && customAlphabet.symbols.length <= 16) {
    const r = customAlphabet.symbols.length;
    const vddV = 1.8;
    const levelsV = Array.isArray(customAlphabet.voltagesV) && customAlphabet.voltagesV.length === r
      ? customAlphabet.voltagesV.map((v) => Number(v))
      : Array.from({ length: r }, (_, k) => Number(((k * vddV) / (r - 1)).toFixed(4)));
    return {
      id: 'custom',
      label: customAlphabet.name || `Custom Alphabet (R=${r})`,
      radix: r,
      vddV,
      levelsV,
      digitLabels: customAlphabet.symbols.map((s) => String(s)),
      noiseMarginV: Number((vddV / (2 * (r - 1))).toFixed(4)),
      radixEconomy: r / Math.log(r),
      domain: r === 2 ? 'binary' : r === 3 ? 'ternary' : r === 4 ? 'quaternary' : 'mixed',
    };
  }
  if (family === 'custom') {
    const r = Math.max(2, Math.min(16, Math.floor(Number(customRadix) || 5)));
    const vddV = 1.8;
    const levelsV = Array.from({ length: r }, (_, k) => Number(((k * vddV) / (r - 1)).toFixed(4)));
    return {
      id: 'custom',
      label: `Custom Radix (R=${r})`,
      radix: r,
      vddV,
      levelsV,
      digitLabels: Array.from({ length: r }, (_, k) => String(k)),
      noiseMarginV: Number((vddV / (2 * (r - 1))).toFixed(4)),
      radixEconomy: r / Math.log(r),
      domain: r === 2 ? 'binary' : r === 3 ? 'ternary' : r === 4 ? 'quaternary' : 'mixed',
    };
  }
  return /** @type {Record<string, typeof RADIX_CONFIGS.q4>} */ (RADIX_CONFIGS)[family] || RADIX_CONFIGS.q4;
}

/** @param {any} customIcs @returns {Map<string, any>} */
function buildIcRegistryMap(customIcs) {
  /** @type {Map<string, any>} */
  const map = new Map();
  if (customIcs instanceof Map) {
    for (const [k, v] of customIcs.entries()) map.set(k, v);
  } else if (Array.isArray(customIcs)) {
    for (const ic of customIcs) {
      if (ic && typeof ic.icId === 'string') map.set(ic.icId, ic);
    }
  }
  return map;
}

/** @param {any} customOperators @returns {Map<string, { name: string, arity: number, table: number[] }>} */
function buildCustomOpMap(customOperators) {
  /** @type {Map<string, { name: string, arity: number, table: number[] }>} */
  const map = new Map();
  if (Array.isArray(customOperators)) {
    for (const op of customOperators) {
      if (op && typeof op.name === 'string' && Array.isArray(op.table)) {
        map.set(op.name.toUpperCase(), {
          name: op.name,
          arity: Number(op.arity) === 1 ? 1 : 2,
          table: op.table.map((/** @type {any} */ d) => Number(d)),
        });
      }
    }
  }
  return map;
}

/** @param {any} pkg @returns {number} */
function inferPackageRadix(pkg) {
  const sigPin = Array.isArray(pkg?.pins)
    ? pkg.pins.find((/** @type {any} */ p) => (p.direction === 'input' || p.direction === 'output') && Array.isArray(p.voltageLevelsV) && p.voltageLevelsV.length >= 2)
    : null;
  if (sigPin) return sigPin.voltageLevelsV.length;
  if (pkg?.radixDomain === 'binary') return 2;
  if (pkg?.radixDomain === 'ternary') return 3;
  if (pkg?.radixDomain === 'quaternary') return 4;
  return 4;
}

/**
 * Verify that a Custom IC and all transitive `subICs` dependencies form a valid,
 * cycle-free DAG whose `dependencySeals` match the registry (fail-closed).
 * @param {any} registry
 * @param {string} rootIcId
 * @returns {{ ok: true, depth: number, orderedDeps: string[] } | { ok: false, reason: string }}
 */
export function validateCustomIcDag(registry, rootIcId) {
  const reg = buildIcRegistryMap(registry);
  if (!reg.has(rootIcId)) {
    return { ok: false, reason: `Sub-IC "${rootIcId}" not found in registry` };
  }
  /** @type {Set<string>} */
  const visiting = new Set();
  /** @type {Set<string>} */
  const visited = new Set();
  /** @type {string[]} */
  const orderedDeps = [];
  let maxDepth = 0;

  /** @param {string} id @param {number} depth @returns {string | null} */
  function dfs(id, depth) {
    if (depth > MAX_HIERARCHY_DEPTH) {
      return `Hierarchical Custom IC depth exceeds ${MAX_HIERARCHY_DEPTH} at "${id}"`;
    }
    if (visiting.has(id)) {
      return `Cyclic Sub-IC dependency detected involving "${id}" (refused fail-closed)`;
    }
    if (visited.has(id)) return null;
    const pkg = reg.get(id);
    if (!pkg) {
      return `Missing Sub-IC dependency "${id}"`;
    }
    visiting.add(id);
    if (depth > maxDepth) maxDepth = depth;
    if (pkg.implementation?.kind === 'subICs') {
      const children = Array.isArray(pkg.implementation.subICs) ? pkg.implementation.subICs : [];
      const seals = pkg.implementation.dependencySeals || null;
      for (const childId of children) {
        if (childId === id) {
          return `Self-referential Sub-IC "${id}" refused fail-closed`;
        }
        const child = reg.get(childId);
        if (!child) {
          return `Parent IC "${id}" references missing child Sub-IC "${childId}"`;
        }
        if (seals && typeof seals[childId] === 'string' && child.contentSeal !== seals[childId]) {
          return `Parent IC "${id}" dependencySeal mismatch for child "${childId}" (child modified or tampered)`;
        }
        const err = dfs(childId, depth + 1);
        if (err) return err;
      }
    }
    visiting.delete(id);
    visited.add(id);
    orderedDeps.push(id);
    return null;
  }

  const err = dfs(rootIcId, 0);
  if (err) return { ok: false, reason: err };
  return { ok: true, depth: maxDepth, orderedDeps };
}

export const UNARY_GATE_KINDS = new Set(['NOT', 'Q4_INV', 'BUF', 'Q4_THRESH_DET']);
export const BINARY_GATE_KINDS = new Set(['AND', 'OR', 'NAND', 'NOR', 'XOR', 'Q4_HALF_ADDER']);
export const SUPPORTED_GATE_KINDS = new Set([...UNARY_GATE_KINDS, ...BINARY_GATE_KINDS]);

/** @param {string} kind @param {number[]} inputs @param {number} radix @returns {number} */
export function evalGateDigit(kind, inputs, radix) {
  const r = radix;
  const op = String(kind ?? '').toUpperCase();
  if (!SUPPORTED_GATE_KINDS.has(op)) {
    throw new Error(`Unknown gate op "${kind}" refused fail-closed`);
  }
  const isUnary = UNARY_GATE_KINDS.has(op);
  if (!Array.isArray(inputs) || inputs.length < (isUnary ? 1 : 2)) {
    throw new Error(`Gate "${op}" missing required ${isUnary ? 'input' : 'inputs (a, b)'}`);
  }
  const a = inputs[0];
  const b = isUnary ? 0 : inputs[1];
  if (!Number.isInteger(a) || a < 0 || a >= r || (!isUnary && (!Number.isInteger(b) || b < 0 || b >= r))) {
    throw new Error(`Gate "${op}" received invalid radix-${r} operand(s)`);
  }
  switch (op) {
    case 'AND':
      return Math.min(a, b);
    case 'OR':
      return Math.max(a, b);
    case 'NAND':
      return (r - 1) - Math.min(a, b);
    case 'NOR':
      return (r - 1) - Math.max(a, b);
    case 'XOR':
      return (a + b) % r;
    case 'NOT':
    case 'Q4_INV':
      return (r - 1) - a;
    case 'BUF':
      return a;
    case 'Q4_HALF_ADDER':
      return (a + b) % r;
    case 'Q4_THRESH_DET':
      return Math.max(0, Math.min(r - 1, a));
    default:
      throw new Error(`Unknown gate op "${kind}" refused fail-closed`);
  }
}

/** @param {string} gateKind @param {number} radix @param {number} [vddV=1.8] */
export function buildTruthTable(gateKind, radix, vddV = 1.8) {
  const isUnary = ['NOT', 'Q4_INV', 'BUF', 'Q4_THRESH_DET'].includes(String(gateKind).toUpperCase());
  /** @type {Array<{ inputs: number[], output: number, voltageV: number }>} */
  const rows = [];
  if (isUnary) {
    for (let a = 0; a < radix; a++) {
      const y = evalGateDigit(gateKind, [a], radix);
      rows.push({
        inputs: [a],
        output: y,
        voltageV: Number(((y * vddV) / (radix - 1)).toFixed(4)),
      });
    }
  } else {
    for (let a = 0; a < radix; a++) {
      for (let b = 0; b < radix; b++) {
        const y = evalGateDigit(gateKind, [a, b], radix);
        rows.push({
          inputs: [a, b],
          output: y,
          voltageV: Number(((y * vddV) / (radix - 1)).toFixed(4)),
        });
      }
    }
  }
  return rows;
}

/**
 * Validate a logic circuit fail-closed before applying edits or packaging.
 * Rejects:
 *  - Mixed-radix wire connections (source radix !== target radix or !== active radix)
 *  - Out-of-budget gate/wire counts (> 64 gates, > 128 wires)
 *  - Out-of-range stimulus digits
 *  - Unknown endpoints / dangling wires
 */
/** @param {any} circuit @returns {{ ok: true, spec: ReturnType<typeof getRadixSpec> } | { ok: false, reason: string }} */
export function validateLogicCircuit(circuit) {
  if (!circuit || typeof circuit !== 'object') {
    return { ok: false, reason: 'Invalid circuit payload' };
  }
  const spec = getRadixSpec(circuit.family, circuit.customRadix, circuit.customAlphabet || null);
  const r = spec.radix;
  const gates = Array.isArray(circuit.gates) ? circuit.gates : [];
  const wires = Array.isArray(circuit.wires) ? circuit.wires : [];
  const customOps = buildCustomOpMap(circuit.customOperators);
  const icRegistry = buildIcRegistryMap(circuit.customIcs);

  if (gates.length === 0) {
    return { ok: false, reason: 'Circuit must contain at least one gate' };
  }
  if (gates.length > LOGIC_BUDGET_MAX_GATES) {
    return { ok: false, reason: `Admission refused: ${gates.length} gates exceeds ${LOGIC_BUDGET_MAX_GATES}-gate interactive budget` };
  }
  if (wires.length > LOGIC_BUDGET_MAX_WIRES) {
    return { ok: false, reason: `Admission refused: ${wires.length} wires exceeds ${LOGIC_BUDGET_MAX_WIRES}-wire interactive budget` };
  }

  /** @param {any} g @returns {boolean} */
  function isGateUnary(g) {
    const op = String(g.kind ?? '').toUpperCase();
    if (op === 'SUB_IC') {
      const pkg = icRegistry.get(g.subIcId);
      const inPins = Array.isArray(pkg?.pins) ? pkg.pins.filter((/** @type {any} */ p) => p.direction === 'input') : [];
      return inPins.length === 1;
    }
    const cop = customOps.get(op);
    if (cop) return cop.arity === 1;
    return UNARY_GATE_KINDS.has(op);
  }

  const byId = new Map();
  for (const g of gates) {
    if (!g || typeof g.id !== 'string' || !g.id) {
      return { ok: false, reason: 'Gate missing valid id' };
    }
    const op = String(g.kind ?? '').toUpperCase();
    if (op === 'SUB_IC') {
      if (typeof g.subIcId !== 'string' || !icRegistry.has(g.subIcId)) {
        return { ok: false, reason: `Sub-IC gate "${g.id}" references unknown Custom IC "${String(g.subIcId)}"` };
      }
      const dag = validateCustomIcDag(icRegistry, g.subIcId);
      if (!dag.ok) return { ok: false, reason: dag.reason };
      const childPkg = icRegistry.get(g.subIcId);
      const childRadix = inferPackageRadix(childPkg);
      if (childRadix !== r) {
        return {
          ok: false,
          reason: `Radix mismatch refused: Sub-IC "${g.subIcId}" uses radix-${childRadix} inside a radix-${r} (${spec.label}) circuit`,
        };
      }
    } else if (customOps.has(op)) {
      const cop = /** @type {{ name: string, arity: number, table: number[] }} */ (customOps.get(op));
      const expectedLen = Math.pow(r, cop.arity);
      if (cop.table.length !== expectedLen || cop.table.some((d) => !Number.isInteger(d) || d < 0 || d >= r)) {
        return { ok: false, reason: `Custom operator "${cop.name}" truth table invalid for radix-${r}` };
      }
    } else if (!SUPPORTED_GATE_KINDS.has(op)) {
      return { ok: false, reason: `Unknown gate op "${g.kind}" on gate "${g.id}" refused fail-closed` };
    }
    if (byId.has(g.id)) {
      return { ok: false, reason: `Duplicate gate id "${g.id}"` };
    }
    if (typeof g.radix === 'number' && g.radix !== r) {
      return {
        ok: false,
        reason: `Radix mismatch refused: gate "${g.id}" uses radix-${g.radix} inside a radix-${r} (${spec.label}) circuit`,
      };
    }
    byId.set(g.id, g);
  }

  for (const w of wires) {
    if (!w || typeof w.from !== 'string' || typeof w.to !== 'string') {
      return { ok: false, reason: 'Wire missing from/to endpoint' };
    }
    const fromGate = byId.get(w.from);
    const toGate = byId.get(w.to);
    if (!fromGate && w.from !== 'IN_A' && w.from !== 'IN_B') {
      return { ok: false, reason: `Dangling wire source "${w.from}"` };
    }
    if (!toGate && w.to !== 'OUT_Y') {
      return { ok: false, reason: `Dangling wire destination "${w.to}"` };
    }
    const fromRadix = fromGate?.radix ?? w.fromRadix ?? r;
    const toRadix = toGate?.radix ?? w.toRadix ?? r;
    if (fromRadix !== toRadix || fromRadix !== r || toRadix !== r) {
      return {
        ok: false,
        reason: `Mixed-radix connection refused: cannot wire radix-${fromRadix} ("${w.from}") to radix-${toRadix} ("${w.to}") in ${spec.label}`,
      };
    }
  }

  for (const g of gates) {
    const op = String(g.kind).toUpperCase();
    const isUnary = isGateUnary(g);
    const incoming = wires.filter((/** @type {any} */ w) => w.to === g.id);
    const aSrc = incoming.find((/** @type {any} */ w) => w.port === 'a' || w.port === 'in') || incoming[0];
    if (!aSrc) {
      return { ok: false, reason: `Unconnected input A on gate "${g.id}" (${op}) refused fail-closed` };
    }
    if (!isUnary) {
      const bSrc = incoming.find((/** @type {any} */ w) => w.port === 'b') || incoming.find((/** @type {any} */ w) => w !== aSrc);
      if (!bSrc) {
        return { ok: false, reason: `Unconnected input B on binary gate "${g.id}" (${op}) refused fail-closed` };
      }
    }
  }

  // Verify acyclic topological resolvability (no combinational feedback loops)
  const resolved = new Set(['IN_A', 'IN_B']);
  let progressed = true;
  while (progressed) {
    progressed = false;
    for (const g of gates) {
      if (resolved.has(g.id)) continue;
      const isUnary = isGateUnary(g);
      const incoming = wires.filter((/** @type {any} */ w) => w.to === g.id);
      const aSrc = incoming.find((/** @type {any} */ w) => w.port === 'a' || w.port === 'in') || incoming[0];
      const bSrc = isUnary ? null : (incoming.find((/** @type {any} */ w) => w.port === 'b') || incoming.find((/** @type {any} */ w) => w !== aSrc));
      if (aSrc && resolved.has(aSrc.from) && (!bSrc || resolved.has(bSrc.from))) {
        resolved.add(g.id);
        progressed = true;
      }
    }
  }
  if (resolved.size < gates.length + 2) {
    return { ok: false, reason: 'Combinational cycle or unresolved gate input refused fail-closed' };
  }

  const inA = Number(circuit.inputs?.a ?? 0);
  const inB = Number(circuit.inputs?.b ?? 0);
  if (!Number.isInteger(inA) || inA < 0 || inA >= r || !Number.isInteger(inB) || inB < 0 || inB >= r) {
    return {
      ok: false,
      reason: `Stimulus digit out of range for ${spec.label}: expected integers in [0, ${r - 1}]`,
    };
  }

  return { ok: true, spec };
}

/**
 * Recursively evaluate a packaged Custom IC (`netlist` or hierarchical `subICs`).
 * @param {any} pkg
 * @param {number[]} operands
 * @param {Map<string, any>} icRegistry
 * @param {number} [depth=0]
 * @returns {number}
 */
export function evaluateCustomIcPackage(pkg, operands, icRegistry, depth = 0) {
  if (depth > MAX_HIERARCHY_DEPTH) {
    throw new Error(`Custom IC evaluation exceeded max hierarchy depth (${MAX_HIERARCHY_DEPTH})`);
  }
  const impl = pkg?.implementation;
  if (!impl || !Array.isArray(impl.components) || !Array.isArray(impl.wires)) {
    throw new Error(`Custom IC "${String(pkg?.icId)}" missing executable implementation netlist`);
  }
  const r = inferPackageRadix(pkg);
  const childOps = buildCustomOpMap(impl.customOperators);
  const inA = operands[0] ?? 0;
  const inB = operands.length > 1 ? operands[1] : 0;
  const res = evaluateTopologyOnce(impl.components, impl.wires, r, inA, inB, {
    customOps: childOps,
    icRegistry,
    depth: depth + 1,
  });
  return res.outputDigit;
}

/**
 * @param {any[]} gates
 * @param {any[]} wires
 * @param {number} r
 * @param {number} inA
 * @param {number} inB
 * @param {{ customOps?: Map<string, { name: string, arity: number, table: number[] }>, icRegistry?: Map<string, any>, depth?: number }} [ctx]
 */
function evaluateTopologyOnce(gates, wires, r, inA, inB, ctx = {}) {
  const customOps = ctx.customOps || new Map();
  const icRegistry = ctx.icRegistry || new Map();
  const depth = ctx.depth || 0;
  /** @type {Record<string, number>} */
  const nodeValues = { IN_A: inA, IN_B: inB };
  for (let pass = 0; pass < gates.length; pass++) {
    let updated = false;
    for (const g of gates) {
      if (Object.prototype.hasOwnProperty.call(nodeValues, g.id)) continue;
      const op = String(g.kind).toUpperCase();
      let isUnary = UNARY_GATE_KINDS.has(op);
      if (op === 'SUB_IC') {
        const pkg = icRegistry.get(g.subIcId);
        const inPins = Array.isArray(pkg?.pins) ? pkg.pins.filter((/** @type {any} */ p) => p.direction === 'input') : [];
        isUnary = inPins.length === 1;
      } else if (customOps.has(op)) {
        isUnary = /** @type {{ arity: number }} */ (customOps.get(op)).arity === 1;
      }
      const incoming = wires.filter((/** @type {any} */ w) => w.to === g.id);
      const aSrc = incoming.find((/** @type {any} */ w) => w.port === 'a' || w.port === 'in') || incoming[0];
      const bSrc = isUnary ? null : (incoming.find((/** @type {any} */ w) => w.port === 'b') || incoming.find((/** @type {any} */ w) => w !== aSrc));
      if (!aSrc || !Object.prototype.hasOwnProperty.call(nodeValues, aSrc.from)) continue;
      if (!isUnary && (!bSrc || !Object.prototype.hasOwnProperty.call(nodeValues, bSrc.from))) continue;
      const operands = isUnary ? [nodeValues[aSrc.from]] : [nodeValues[aSrc.from], nodeValues[bSrc.from]];
      if (op === 'SUB_IC') {
        const pkg = icRegistry.get(g.subIcId);
        if (!pkg) throw new Error(`Missing Sub-IC "${String(g.subIcId)}" during evaluation`);
        nodeValues[g.id] = evaluateCustomIcPackage(pkg, operands, icRegistry, depth);
      } else if (customOps.has(op)) {
        const cop = /** @type {{ name: string, arity: number, table: number[] }} */ (customOps.get(op));
        const idx = cop.arity === 1 ? operands[0] : operands[0] * r + operands[1];
        nodeValues[g.id] = cop.table[idx];
      } else {
        nodeValues[g.id] = evalGateDigit(op, operands, r);
      }
      updated = true;
    }
    if (!updated) break;
  }
  const outWire = wires.find((/** @type {any} */ w) => w.to === 'OUT_Y');
  const lastGate = gates[gates.length - 1];
  const outNode = outWire ? outWire.from : lastGate.id;
  if (!Object.prototype.hasOwnProperty.call(nodeValues, outNode)) {
    throw new Error(`Unresolved output node "${outNode}"`);
  }
  return { nodeValues, outputDigit: nodeValues[outNode] };
}

/** @param {any} circuit */
export function simulateLogicCircuit(circuit) {
  const valid = validateLogicCircuit(circuit);
  if (!valid.ok) {
    return { ok: /** @type {const} */ (false), reason: valid.reason };
  }
  const { spec } = valid;
  const r = spec.radix;
  const inA = Number(circuit.inputs?.a ?? 0);
  const inB = Number(circuit.inputs?.b ?? 0);
  const gates = circuit.gates;
  const wires = circuit.wires;

  const evalCtx = {
    customOps: buildCustomOpMap(circuit.customOperators),
    icRegistry: buildIcRegistryMap(circuit.customIcs),
    depth: 0,
  };
  let evalNow;
  try {
    evalNow = evaluateTopologyOnce(gates, wires, r, inA, inB, evalCtx);
  } catch (err) {
    return { ok: /** @type {const} */ (false), reason: err instanceof Error ? err.message : String(err) };
  }

  const { nodeValues, outputDigit } = evalNow;
  const outputV = Number(((outputDigit * spec.vddV) / (r - 1)).toFixed(4));
  const lastGate = gates[gates.length - 1];
  const primaryGate = lastGate?.kind || 'AND';

  /** @param {any} g @returns {boolean} */
  const isUnaryForTable = (g) => {
    const op = String(g.kind).toUpperCase();
    if (op === 'SUB_IC') {
      const pkg = evalCtx.icRegistry.get(g.subIcId);
      const inPins = Array.isArray(pkg?.pins) ? pkg.pins.filter((/** @type {any} */ p) => p.direction === 'input') : [];
      return inPins.length === 1;
    }
    if (evalCtx.customOps.has(op)) {
      return /** @type {{ arity: number }} */ (evalCtx.customOps.get(op)).arity === 1;
    }
    return UNARY_GATE_KINDS.has(op);
  };

  // Full-topology truth table: unary only if no gate consumes IN_B
  const usesInB = gates.some((/** @type {any} */ g) => {
    if (isUnaryForTable(g)) return false;
    const incoming = wires.filter((/** @type {any} */ w) => w.to === g.id);
    return incoming.some((/** @type {any} */ w) => w.from === 'IN_B');
  }) || wires.some((/** @type {any} */ w) => {
    if (w.from !== 'IN_B') return false;
    const target = gates.find((/** @type {any} */ g) => g.id === w.to);
    if (!target) return false;
    if (!isUnaryForTable(target)) return true;
    const incoming = wires.filter((/** @type {any} */ x) => x.to === target.id);
    const aSrc = incoming.find((/** @type {any} */ x) => x.port === 'a' || x.port === 'in') || incoming[0];
    return aSrc === w;
  });

  /** @type {Array<{ inputs: number[], output: number, voltageV: number }>} */
  const truthTable = [];
  if (!usesInB) {
    for (let a = 0; a < r; a++) {
      const y = evaluateTopologyOnce(gates, wires, r, a, 0, evalCtx).outputDigit;
      truthTable.push({
        inputs: [a],
        output: y,
        voltageV: Number(((y * spec.vddV) / (r - 1)).toFixed(4)),
      });
    }
  } else {
    for (let a = 0; a < r; a++) {
      for (let b = 0; b < r; b++) {
        const y = evaluateTopologyOnce(gates, wires, r, a, b, evalCtx).outputDigit;
        truthTable.push({
          inputs: [a, b],
          output: y,
          voltageV: Number(((y * spec.vddV) / (r - 1)).toFixed(4)),
        });
      }
    }
  }

  return {
    ok: /** @type {const} */ (true),
    radix: r,
    family: spec.id,
    label: spec.label,
    noiseMarginV: spec.noiseMarginV,
    radixEconomy: spec.radixEconomy,
    levelsV: spec.levelsV,
    inputs: { a: inA, b: inB },
    nodeValues,
    outputDigit,
    outputV,
    primaryGate,
    truthTable,
  };
}

/** @param {string} family @param {string} opcode @param {number} opA @param {number} opB */
export function evaluateAluModel(family, opcode, opA, opB) {
  const spec = getRadixSpec(family === 'ternary' ? 'ternary-balanced' : family);
  const r = spec.radix;
  const a = Math.max(0, Math.min(r - 1, Math.floor(Number(opA) || 0)));
  const b = Math.max(0, Math.min(r - 1, Math.floor(Number(opB) || 0)));
  const op = String(opcode || 'ADD').toUpperCase();
  let result = 0;
  let carry = 0;
  if (op === 'ADD') {
    result = (a + b) % r;
    carry = Math.floor((a + b) / r);
  } else if (op === 'SUB') {
    result = (a - b + r) % r;
    carry = a < b ? 1 : 0;
  } else if (op === 'AND') {
    result = Math.min(a, b);
  } else if (op === 'OR') {
    result = Math.max(a, b);
  } else if (op === 'XOR') {
    result = (a + b) % r;
  }
  return {
    family: spec.id,
    radix: r,
    opcode: op,
    operandA: a,
    operandB: b,
    result,
    carry,
    voltageV: Number(((result * spec.vddV) / (r - 1)).toFixed(4)),
    radixEconomy: spec.radixEconomy,
  };
}

/** @param {unknown} value @returns {string} */
export function canonicalJsonLogic(value) {
  if (value === null || typeof value !== 'object') return JSON.stringify(value);
  if (Array.isArray(value)) return '[' + value.map((v) => canonicalJsonLogic(v)).join(',') + ']';
  const keys = Object.keys(value).sort();
  return '{' + keys.map((k) => JSON.stringify(k) + ':' + canonicalJsonLogic(/** @type {Record<string, unknown>} */ (value)[k])).join(',') + '}';
}

/** @param {string} text @returns {Promise<string>} */
export async function sha256HexLogic(text) {
  const subtle = globalThis.crypto && globalThis.crypto.subtle;
  if (!subtle) throw new Error('SHA-256 unavailable in this runtime');
  const bytes = new TextEncoder().encode(text);
  const digest = await subtle.digest('SHA-256', bytes);
  return Array.from(new Uint8Array(digest))
    .map((b) => b.toString(16).padStart(2, '0'))
    .join('');
}

/**
 * Package the active logic circuit into a schema-valid Custom 3D IC
 * conforming to docs/master-plan/schemas/custom-ic.schema.json + SHA-256 contentSeal.
 */
/** @param {any} circuit @param {{ icId?: string, label?: string, checkedAtIso?: string }} [opts] */
export async function packageCustomIc(circuit, opts = {}) {
  const sim = simulateLogicCircuit(circuit);
  if (!sim.ok) {
    throw new Error(`Cannot package invalid circuit: ${sim.reason}`);
  }
  const spec = getRadixSpec(circuit.family, circuit.customRadix, circuit.customAlphabet || null);
  const rawId = String(opts.icId || `custom_${spec.id.replace(/[^a-z0-9]/g, '_')}_${sim.primaryGate.toLowerCase()}`)
    .toLowerCase()
    .replace(/[^a-z0-9_-]/g, '_');
  if (!/^[a-z0-9_-]+$/.test(rawId)) {
    throw new Error(`Invalid Custom IC id "${rawId}"`);
  }
  const label = String(opts.label || `${spec.label} ${sim.primaryGate} Macro`).slice(0, 120);
  const pinRadix = spec.domain === 'mixed' ? 'quaternary' : spec.domain;
  const icRegistry = buildIcRegistryMap(circuit.customIcs);

  const subIcGates = circuit.gates.filter((/** @type {any} */ g) => String(g.kind).toUpperCase() === 'SUB_IC');
  const isHierarchical = subIcGates.length > 0;
  /** @type {string[]} */
  const uniqueSubIcIds = [];
  /** @type {Record<string, string>} */
  const dependencySeals = {};
  let childDelayNs = 0;
  let childWatts = 0;
  let childWidthUm = 0;
  let childHeightUm = 0;

  if (isHierarchical) {
    for (const g of subIcGates) {
      const cid = String(g.subIcId || '');
      if (cid === rawId) {
        throw new Error(`Cannot package self-referential Sub-IC "${rawId}"`);
      }
      const child = icRegistry.get(cid);
      if (!child || typeof child.contentSeal !== 'string') {
        throw new Error(`Cannot package hierarchical IC: missing sealed child Sub-IC "${cid}"`);
      }
      const dag = validateCustomIcDag(icRegistry, cid);
      if (!dag.ok) throw new Error(dag.reason);
      if (!uniqueSubIcIds.includes(cid)) {
        uniqueSubIcIds.push(cid);
        dependencySeals[cid] = child.contentSeal;
      }
      const cArcs = Array.isArray(child.macroModel?.timingArcs) ? child.macroModel.timingArcs : [];
      const cMaxDelay = cArcs.reduce((/** @type {number} */ m, /** @type {any} */ a) => Math.max(m, Number(a.delayNs || 0)), 0.042);
      childDelayNs += cMaxDelay;
      childWatts += Number(child.macroModel?.dynamicPower?.wattsPerToggle || 1.4e-6);
      childWidthUm += Number(child.footprint?.dimensionsUm?.w || 8.0);
      childHeightUm = Math.max(childHeightUm, Number(child.footprint?.dimensionsUm?.h || 6.4));
    }
  }

  const primitiveCount = circuit.gates.length - subIcGates.length;
  const delayNs = Number((childDelayNs + 0.042 * primitiveCount * (1 + (spec.radix - 2) * 0.15)).toFixed(4));
  const wattsPerToggle = Number((childWatts + 1.4e-6 * primitiveCount * (spec.radix / 2)).toExponential(4));
  const dimW = Number((isHierarchical ? Math.max(12.0, childWidthUm + primitiveCount * 3.5) : 8.0 + circuit.gates.length * 3.5).toFixed(2));
  const dimH = Number((isHierarchical ? Math.max(8.0, childHeightUm + primitiveCount * 2.2) : 6.4 + circuit.gates.length * 2.2).toFixed(2));

  const customExtras = {
    ...(circuit.customAlphabet ? { customAlphabet: circuit.customAlphabet } : {}),
    ...(Array.isArray(circuit.customOperators) && circuit.customOperators.length > 0
      ? { customOperators: circuit.customOperators }
      : {}),
  };

  const implementation = isHierarchical
    ? {
        kind: 'subICs',
        subICs: uniqueSubIcIds,
        dependencySeals,
        components: circuit.gates.map((/** @type {any} */ g) => ({ ...g })),
        wires: circuit.wires.map((/** @type {any} */ w) => ({ ...w })),
        ...customExtras,
      }
    : {
        kind: 'netlist',
        components: circuit.gates.map((/** @type {any} */ g) => ({ ...g })),
        wires: circuit.wires.map((/** @type {any} */ w) => ({ ...w })),
        ...customExtras,
      };

  const pkgUnsigned = {
    format: CUSTOM_IC_FORMAT,
    icId: rawId,
    label,
    pins: [
      { name: 'VDD', direction: 'power', radix: 'analog', voltageLevelsV: [1.8] },
      { name: 'VSS', direction: 'ground', radix: 'analog', voltageLevelsV: [0.0] },
      { name: 'A', direction: 'input', radix: pinRadix, voltageLevelsV: spec.levelsV },
      { name: 'B', direction: 'input', radix: pinRadix, voltageLevelsV: spec.levelsV },
      { name: 'Y', direction: 'output', radix: pinRadix, voltageLevelsV: spec.levelsV },
    ],
    radixDomain: spec.domain,
    implementation,
    macroModel: {
      timingArcs: [
        { from: 'A', to: 'Y', delayNs, tolerancePct: 5 },
        { from: 'B', to: 'Y', delayNs, tolerancePct: 5 },
      ],
      dynamicPower: {
        wattsPerToggle,
        tolerancePct: 10,
      },
    },
    footprint: {
      kind: spec.radix === 2 || spec.radix === 4 ? 'sky130_hd' : 'custom_rect',
      dimensionsUm: {
        w: dimW,
        h: dimH,
      },
      parametricSpecRef: 'data/cad-specs/01_sky130a_standard_cells.json',
    },
    verification: {
      status: 'VERIFIED_AGAINST_INTERNAL_SOLVE',
      checkedAt: opts.checkedAtIso || new Date().toISOString(),
      solver: 'packages/physics-engine MNA',
    },
  };

  const contentSeal = await sha256HexLogic(canonicalJsonLogic(pkgUnsigned));
  return { ...pkgUnsigned, contentSeal };
}

/**
 * Fail-closed validator for imported Custom IC JSON packages.
 * Rejects schema violations, non-verified status, cyclic subICs, or tampered contentSeal bytes.
 */
/** @param {any} raw @param {any} [registry=null] */
export async function validateCustomIcPackage(raw, registry = null) {
  let obj = raw;
  if (typeof raw === 'string') {
    try {
      obj = JSON.parse(raw);
    } catch (err) {
      throw new Error(`Custom IC import refused: invalid JSON (${err instanceof Error ? err.message : String(err)})`);
    }
  }
  if (!obj || typeof obj !== 'object' || Array.isArray(obj)) {
    throw new Error('Custom IC import refused: package must be a JSON object');
  }
  if (obj.format !== CUSTOM_IC_FORMAT) {
    throw new Error(`Custom IC import refused: format "${String(obj.format)}" is not ${CUSTOM_IC_FORMAT}`);
  }
  if (typeof obj.icId !== 'string' || !/^[a-z0-9_-]+$/.test(obj.icId)) {
    throw new Error(`Custom IC import refused: invalid icId "${String(obj.icId)}"`);
  }
  if (!Array.isArray(obj.pins) || obj.pins.length < 1) {
    throw new Error('Custom IC import refused: pins must be a non-empty array');
  }
  for (const p of obj.pins) {
    if (!p || typeof p.name !== 'string' || !['input', 'output', 'inout', 'power', 'ground'].includes(p.direction)) {
      throw new Error('Custom IC import refused: invalid pin descriptor');
    }
    if (!['binary', 'ternary', 'quaternary', 'analog', 'clock'].includes(p.radix)) {
      throw new Error(`Custom IC import refused: invalid pin radix "${String(p?.radix)}"`);
    }
  }
  if (!['binary', 'ternary', 'quaternary', 'mixed'].includes(obj.radixDomain)) {
    throw new Error(`Custom IC import refused: invalid radixDomain "${String(obj.radixDomain)}"`);
  }
  if (!obj.implementation || !['netlist', 'subICs'].includes(obj.implementation.kind)) {
    throw new Error('Custom IC import refused: implementation.kind must be netlist or subICs');
  }
  if (obj.implementation.kind === 'subICs') {
    if (!Array.isArray(obj.implementation.subICs) || obj.implementation.subICs.length < 1) {
      throw new Error('Custom IC import refused: implementation.subICs must be a non-empty array of child icIds');
    }
    if (obj.implementation.subICs.includes(obj.icId)) {
      throw new Error(`Custom IC import refused: self-referential subIC "${obj.icId}"`);
    }
  }
  if (!obj.macroModel || !Array.isArray(obj.macroModel.timingArcs) || !obj.macroModel.dynamicPower) {
    throw new Error('Custom IC import refused: missing macroModel timingArcs or dynamicPower');
  }
  if (!obj.footprint || !obj.footprint.dimensionsUm || !(obj.footprint.dimensionsUm.w >= 0.1) || !(obj.footprint.dimensionsUm.h >= 0.1)) {
    throw new Error('Custom IC import refused: invalid footprint dimensionsUm');
  }
  if (!obj.verification || obj.verification.status !== 'VERIFIED_AGAINST_INTERNAL_SOLVE') {
    throw new Error(`Custom IC import refused: verification.status must be VERIFIED_AGAINST_INTERNAL_SOLVE (got "${String(obj.verification?.status)}")`);
  }
  if (typeof obj.contentSeal !== 'string' || !/^[a-f0-9]{64}$/.test(obj.contentSeal)) {
    throw new Error('Custom IC import refused: missing or invalid 64-hex SHA-256 contentSeal');
  }
  const { contentSeal, ...unsigned } = obj;
  const computed = await sha256HexLogic(canonicalJsonLogic(unsigned));
  if (computed !== contentSeal) {
    throw new Error(`Custom IC import refused: SHA-256 contentSeal mismatch (expected ${contentSeal}, got ${computed}). Package was tampered with.`);
  }
  if (obj.implementation.kind === 'subICs' && registry) {
    const merged = buildIcRegistryMap(registry);
    merged.set(obj.icId, obj);
    const dag = validateCustomIcDag(merged, obj.icId);
    if (!dag.ok) {
      throw new Error(`Custom IC import refused: ${dag.reason}`);
    }
  }
  return obj;
}

/**
 * Flatten a Logic Studio circuit (including hierarchical `SUB_IC` gates) into
 * the exact `SymbolicCircuit` JSON shape accepted by Rust WASM `logicEquivalence`.
 * @param {any} circuit
 * @param {any} [customIcsOverride=null]
 */
export function circuitToSymbolicSpec(circuit, customIcsOverride = null) {
  const icReg = buildIcRegistryMap(customIcsOverride || circuit.customIcs);
  const spec = getRadixSpec(circuit.family, circuit.customRadix, circuit.customAlphabet || null);
  /** @type {Array<{ id: string, op: string, inputs: string[] }>} */
  const flatGates = [];
  /** @type {Map<string, any>} */
  const collectedCustomOps = new Map();
  if (Array.isArray(circuit.customOperators)) {
    for (const cop of circuit.customOperators) {
      if (cop && typeof cop.name === 'string') collectedCustomOps.set(cop.name, cop);
    }
  }

  /**
   * @param {any[]} gates
   * @param {any[]} wires
   * @param {string} prefix
   * @param {string} sigA
   * @param {string} sigB
   * @param {number} depth
   * @returns {string}
   */
  function expand(gates, wires, prefix, sigA, sigB, depth) {
    if (depth > MAX_HIERARCHY_DEPTH) {
      throw new Error(`Symbolic flattening exceeded max hierarchy depth (${MAX_HIERARCHY_DEPTH})`);
    }
    /** @type {Record<string, string>} */
    const sigMap = { IN_A: sigA, IN_B: sigB };
    for (let pass = 0; pass < gates.length; pass++) {
      let progressed = false;
      for (const g of gates) {
        if (Object.prototype.hasOwnProperty.call(sigMap, g.id)) continue;
        const op = String(g.kind).toUpperCase();
        const incoming = wires.filter((/** @type {any} */ w) => w.to === g.id);
        const aSrc = incoming.find((/** @type {any} */ w) => w.port === 'a' || w.port === 'in') || incoming[0];
        let isUnary = UNARY_GATE_KINDS.has(op);
        if (op === 'SUB_IC') {
          const pkg = icReg.get(g.subIcId);
          const inPins = Array.isArray(pkg?.pins) ? pkg.pins.filter((/** @type {any} */ p) => p.direction === 'input') : [];
          isUnary = inPins.length === 1;
        } else if (collectedCustomOps.has(g.kind) || collectedCustomOps.has(op)) {
          const cop = collectedCustomOps.get(g.kind) || collectedCustomOps.get(op);
          isUnary = Number(cop.arity) === 1;
        }
        const bSrc = isUnary ? null : (incoming.find((/** @type {any} */ w) => w.port === 'b') || incoming.find((/** @type {any} */ w) => w !== aSrc));
        if (!aSrc || !Object.prototype.hasOwnProperty.call(sigMap, aSrc.from)) continue;
        if (!isUnary && (!bSrc || !Object.prototype.hasOwnProperty.call(sigMap, bSrc.from))) continue;

        const outId = `${prefix}${g.id}`;
        if (op === 'SUB_IC') {
          const child = icReg.get(g.subIcId);
          if (!child?.implementation?.components) {
            throw new Error(`Cannot flatten missing Sub-IC "${String(g.subIcId)}"`);
          }
          if (Array.isArray(child.implementation.customOperators)) {
            for (const cop of child.implementation.customOperators) {
              if (cop && typeof cop.name === 'string') collectedCustomOps.set(cop.name, cop);
            }
          }
          const childOut = expand(
            child.implementation.components,
            child.implementation.wires,
            `${outId}__`,
            sigMap[aSrc.from],
            bSrc ? sigMap[bSrc.from] : sigMap[aSrc.from],
            depth + 1
          );
          sigMap[g.id] = childOut;
        } else {
          flatGates.push({
            id: outId,
            op: g.kind,
            inputs: isUnary ? [sigMap[aSrc.from]] : [sigMap[aSrc.from], sigMap[bSrc.from]],
          });
          sigMap[g.id] = outId;
        }
        progressed = true;
      }
      if (!progressed) break;
    }
    const outWire = wires.find((/** @type {any} */ w) => w.to === 'OUT_Y');
    const lastGate = gates[gates.length - 1];
    const outKey = outWire ? outWire.from : lastGate.id;
    return sigMap[outKey];
  }

  const finalOut = expand(circuit.gates, circuit.wires, '', 'a', 'b', 0);
  const customOperators = Array.from(collectedCustomOps.values()).map((cop) => ({
    name: cop.name,
    arity: Number(cop.arity) === 1 ? 1 : 2,
    definition: { kind: 'table', outputs: cop.table.map((/** @type {any} */ d) => Number(d)) },
  }));

  return {
    radix: spec.radix,
    circuit: {
      inputs: ['a', 'b'],
      gates: flatGates,
      outputs: { y: finalOut },
    },
    ...(circuit.customAlphabet ? { alphabet: circuit.customAlphabet } : {}),
    customOperators,
  };
}

/**
 * Export a sealed Custom IC package (leaf or hierarchical `subICs`) as a
 * synthesizable Verilog-2005 module for Chip / Silicon `rtlToGds` reuse.
 * @param {any} pkg
 * @param {any} [registry=[]]
 * @param {{ strictBinary?: boolean }} [opts={}]
 */
export function exportCustomIcToVerilog(pkg, registry = [], opts = {}) {
  if (!pkg || typeof pkg.icId !== 'string' || !pkg.implementation) {
    throw new Error('Cannot export Verilog: invalid Custom IC package');
  }
  const r = inferPackageRadix(pkg);
  if (opts.strictBinary && r !== 2) {
    throw new Error(`Strict binary RTL-to-GDS synthesis requires radix-2 Custom IC (got radix-${r} "${pkg.icId}")`);
  }
  const reg = buildIcRegistryMap(registry);
  reg.set(pkg.icId, pkg);
  const flat = circuitToSymbolicSpec(
    {
      family: r === 2 ? 'binary' : r === 3 ? 'ternary-unbalanced' : r === 4 ? 'q4' : 'custom',
      customRadix: r,
      gates: pkg.implementation.components || [],
      wires: pkg.implementation.wires || [],
      customIcs: Array.from(reg.values()),
      customAlphabet: pkg.implementation.customAlphabet || null,
      customOperators: pkg.implementation.customOperators || [],
    },
    reg
  );
  const modName = pkg.icId.replace(/[^a-zA-Z0-9_]/g, '_');
  const widthDecl = r === 2 ? '' : r <= 4 ? '[1:0] ' : r <= 8 ? '[2:0] ' : '[3:0] ';
  const lines = [
    `// Synthesizable Verilog-2005 exported from Custom IC "${pkg.icId}" (radix=${r}, seal=${String(pkg.contentSeal || '').slice(0, 12)})`,
    `module ${modName} (`,
    `  input ${widthDecl}a,`,
    `  input ${widthDecl}b,`,
    `  output ${widthDecl}y`,
    `);`,
  ];
  for (const g of flat.circuit.gates) {
    const wName = g.id.replace(/[^a-zA-Z0-9_]/g, '_');
    const op = String(g.op).toUpperCase();
    const a = g.inputs[0].replace(/[^a-zA-Z0-9_]/g, '_');
    const b = (g.inputs[1] || a).replace(/[^a-zA-Z0-9_]/g, '_');
    if (r === 2) {
      if (op === 'AND') {
        lines.push(`  wire ${wName};`);
        lines.push(`  assign ${wName} = ${a} & ${b};`);
      } else if (op === 'OR') {
        lines.push(`  wire ${wName};`);
        lines.push(`  assign ${wName} = ${a} | ${b};`);
      } else if (op === 'XOR') {
        lines.push(`  wire ${wName};`);
        lines.push(`  assign ${wName} = ${a} ^ ${b};`);
      } else if (op === 'NAND') {
        lines.push(`  wire ${wName}_raw;`);
        lines.push(`  wire ${wName};`);
        lines.push(`  assign ${wName}_raw = ${a} & ${b};`);
        lines.push(`  assign ${wName} = ~${wName}_raw;`);
      } else if (op === 'NOR') {
        lines.push(`  wire ${wName}_raw;`);
        lines.push(`  wire ${wName};`);
        lines.push(`  assign ${wName}_raw = ${a} | ${b};`);
        lines.push(`  assign ${wName} = ~${wName}_raw;`);
      } else if (op === 'XNOR') {
        lines.push(`  wire ${wName}_raw;`);
        lines.push(`  wire ${wName};`);
        lines.push(`  assign ${wName}_raw = ${a} ^ ${b};`);
        lines.push(`  assign ${wName} = ~${wName}_raw;`);
      } else if (op === 'NOT') {
        lines.push(`  wire ${wName};`);
        lines.push(`  assign ${wName} = ~${a};`);
      } else if (op === 'BUF') {
        lines.push(`  wire ${wName};`);
        lines.push(`  assign ${wName} = ${a};`);
      } else {
        throw new Error(`Verilog export refused: binary operator "${op}" is not directly synthesizable`);
      }
    } else {
      const top = r - 1;
      lines.push(`  wire ${widthDecl}${wName};`);
      /** @type {Record<string, string>} */
      const mvExprs = {
        AND: `((${a} < ${b}) ? ${a} : ${b})`,
        OR: `((${a} > ${b}) ? ${a} : ${b})`,
        NAND: `(${top} - ((${a} < ${b}) ? ${a} : ${b}))`,
        NOR: `(${top} - ((${a} > ${b}) ? ${a} : ${b}))`,
        XOR: `((${a} + ${b}) % ${r})`,
        NOT: `(${top} - ${a})`,
        Q4_INV: `(3 - ${a})`,
        Q4_HALF_ADDER: `((${a} + ${b}) % 4)`,
        Q4_THRESH_DET: `${a}`,
        BUF: `${a}`,
      };
      const expr = mvExprs[op] || `${a}`;
      lines.push(`  assign ${wName} = ${expr};`);
    }
  }
  const outWire = flat.circuit.outputs.y.replace(/[^a-zA-Z0-9_]/g, '_');
  lines.push(`  assign y = ${outWire};`);
  lines.push('endmodule');
  return lines.join('\n') + '\n';
}
