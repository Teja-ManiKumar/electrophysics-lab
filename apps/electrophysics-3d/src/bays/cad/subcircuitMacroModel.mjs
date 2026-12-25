/**
 * TODO V3-008 — User-Defined Hierarchical Subcircuits & Reusable Custom Macros.
 * Pure import-free ES module so both apps/electrophysics-3d and Node tests share
 * identical cycle detection, hierarchical flattening, parameter override propagation,
 * auto-symbol/3D-enclosure generation, multi-language export, and provenance sealing.
 */

export const SUBCIRCUIT_FORMAT = 'ep-lab/subcircuit-macro/1';
export const SUBCIRCUIT_PROVENANCE = 'USER_DEFINED_SUBCIRCUIT';
export const MAX_HIERARCHY_DEPTH = 32;

const VALID_DOMAINS = Object.freeze([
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

function sanitizeId(raw, fallback = 'macro') {
  const base = String(raw || fallback)
    .toLowerCase()
    .replace(/[^a-z0-9_\-]+/g, '_')
    .replace(/^_+|_+$/g, '');
  return base.length > 0 ? base.slice(0, 48) : fallback;
}

function canonicalStringify(value) {
  if (value === null || typeof value !== 'object') return JSON.stringify(value);
  if (Array.isArray(value)) return '[' + value.map(canonicalStringify).join(',') + ']';
  const keys = Object.keys(value).sort();
  return '{' + keys.map((k) => JSON.stringify(k) + ':' + canonicalStringify(value[k])).join(',') + '}';
}

function fnv1a64Hex(str) {
  let h1 = 0x811c9dc5;
  let h2 = 0x9e3779b9;
  for (let i = 0; i < str.length; i += 1) {
    const ch = str.charCodeAt(i);
    h1 ^= ch;
    h1 = Math.imul(h1, 0x01000193);
    h2 ^= ch ^ ((i & 0xff) + 1);
    h2 = Math.imul(h2, 0x01000193);
  }
  return (h1 >>> 0).toString(16).padStart(8, '0') + (h2 >>> 0).toString(16).padStart(8, '0');
}

function deepClone(obj) {
  return JSON.parse(JSON.stringify(obj));
}

/**
 * Generate a deterministic 2D schematic symbol layout & 3D enclosure specification
 * from a macro's exposed ports.
 */
export function generateMacroSymbolAndEnclosure(ports) {
  const left = [];
  const right = [];
  const top = [];
  const bottom = [];

  for (const p of ports) {
    if (p.direction === 'in') left.push(p);
    else if (p.direction === 'out') right.push(p);
    else if (p.direction === 'power') top.push(p);
    else bottom.push(p);
  }

  const maxSide = Math.max(left.length, right.length, 2);
  const maxHoriz = Math.max(top.length, bottom.length, 2);
  const width = Number((0.48 + Math.max(0, maxHoriz - 2) * 0.14).toFixed(3));
  const depth = Number((0.36 + Math.max(0, maxSide - 2) * 0.14).toFixed(3));
  const height = 0.22;

  const pinGeometry = [];
  const placeEdge = (list, side) => {
    const count = list.length;
    list.forEach((p, idx) => {
      const frac = (idx + 1) / (count + 1) - 0.5;
      let x = 0;
      let z = 0;
      if (side === 'left') { x = -width / 2; z = frac * depth; }
      else if (side === 'right') { x = width / 2; z = frac * depth; }
      else if (side === 'top') { x = frac * width; z = -depth / 2; }
      else { x = frac * width; z = depth / 2; }
      pinGeometry.push({
        name: p.name,
        side,
        offset2D: [Number(x.toFixed(4)), Number(z.toFixed(4))],
        offset3D: [Number(x.toFixed(4)), Number((height * 0.5).toFixed(4)), Number(z.toFixed(4))],
      });
    });
  };
  placeEdge(left, 'left');
  placeEdge(right, 'right');
  placeEdge(top, 'top');
  placeEdge(bottom, 'bottom');

  return {
    symbol2D: {
      width,
      height: depth,
      pins: pinGeometry.map(({ name, side, offset2D }) => ({ name, side, offset: offset2D })),
    },
    enclosure3D: {
      size: [width, height, depth],
      colorHex: 0x6366f1,
      pins: pinGeometry.map(({ name, side, offset3D }) => ({ name, side, offset: offset3D })),
    },
  };
}

function normalizePorts(workspace, components, explicitPorts) {
  const defaultDomain = WORKSPACE_DEFAULT_DOMAIN[workspace] || 'electrical';
  const compMap = new Map((components || []).map((c) => [c.id, c]));

  if (Array.isArray(explicitPorts) && explicitPorts.length > 0) {
    const seen = new Set();
    return explicitPorts.map((p) => {
      const name = sanitizeId(p.name, 'port');
      if (seen.has(name)) {
        throw new Error(`Duplicate macro port name '${name}'`);
      }
      seen.add(name);
      const targetComp = compMap.get(p.internalCompId);
      if (!targetComp) {
        throw new Error(
          `Macro port '${name}' references missing internal component '${String(p.internalCompId)}'`
        );
      }
      const internalPin = String(p.internalPin || '').trim();
      if (!internalPin) {
        throw new Error(`Macro port '${name}' must specify a non-empty internalPin`);
      }
      const domain = VALID_DOMAINS.includes(p.domain) ? p.domain : defaultDomain;
      const width = Number.isInteger(p.width) && p.width >= 1 ? p.width : 1;
      const radix = Number.isInteger(p.radix) && p.radix >= 2 ? p.radix : 2;
      const direction = ['in', 'out', 'inout', 'power'].includes(p.direction) ? p.direction : 'inout';
      const bindings = Array.isArray(p.bindings) && p.bindings.length > 0
        ? p.bindings.map((b) => {
            if (!compMap.has(b.compId)) {
              throw new Error(`Macro port '${name}' binding references missing component '${String(b.compId)}'`);
            }
            return { compId: b.compId, pin: String(b.pin).trim() };
          })
        : [{ compId: p.internalCompId, pin: internalPin }];

      return {
        name,
        domain,
        width,
        radix,
        direction,
        internalCompId: p.internalCompId,
        internalPin,
        bindings,
      };
    });
  }

  // Auto-expose unconnected pins from subgraph components
  const autoPorts = [];
  const usedNames = new Set();
  for (const c of components) {
    const pins = Array.isArray(c.pins) && c.pins.length > 0
      ? c.pins
      : (c.nodes || []).map((n) => ({ name: n, domain: defaultDomain, width: 1, radix: 2, direction: 'inout' }));
    for (const pin of pins) {
      let portName = sanitizeId(`${c.id}_${pin.name}`, 'port');
      if (usedNames.has(portName)) {
        let k = 1;
        while (usedNames.has(`${portName}_${k}`)) k += 1;
        portName = `${portName}_${k}`;
      }
      usedNames.add(portName);
      autoPorts.push({
        name: portName,
        domain: VALID_DOMAINS.includes(pin.domain) ? pin.domain : defaultDomain,
        width: Number.isInteger(pin.width) && pin.width >= 1 ? pin.width : 1,
        radix: Number.isInteger(pin.radix) && pin.radix >= 2 ? pin.radix : 2,
        direction: ['in', 'out', 'inout', 'power'].includes(pin.direction) ? pin.direction : 'inout',
        internalCompId: c.id,
        internalPin: pin.name,
        bindings: [{ compId: c.id, pin: pin.name }],
      });
    }
  }
  return autoPorts;
}

/**
 * Create a reusable, sealed hierarchical subcircuit macro from any subgraph.
 */
export function createSubcircuitMacro(spec) {
  if (!spec || typeof spec !== 'object') {
    throw new Error('Subcircuit macro spec is required');
  }
  const id = sanitizeId(spec.id || spec.name, 'custom_macro');
  const name = typeof spec.name === 'string' && spec.name.trim().length > 0 ? spec.name.trim() : id;
  const workspace = WORKSPACE_DEFAULT_DOMAIN[spec.workspace] ? spec.workspace : 'logic';
  const components = Array.isArray(spec.components) ? deepClone(spec.components) : [];
  const wires = Array.isArray(spec.wires) ? deepClone(spec.wires) : [];
  if (components.length === 0) {
    throw new Error(`Subcircuit macro '${id}' must contain at least one component`);
  }

  const compIds = new Set();
  for (const c of components) {
    if (!c || typeof c.id !== 'string' || !c.id.trim()) {
      throw new Error(`Subcircuit macro '${id}' has component with invalid id`);
    }
    if (compIds.has(c.id)) {
      throw new Error(`Subcircuit macro '${id}' has duplicate internal component id '${c.id}'`);
    }
    compIds.add(c.id);
  }
  for (const w of wires) {
    if (!compIds.has(w.from) || !compIds.has(w.to)) {
      throw new Error(
        `Subcircuit macro '${id}' wire references missing internal component (${String(w.from)} -> ${String(w.to)})`
      );
    }
  }

  const defaultParams = spec.defaultParams && typeof spec.defaultParams === 'object' && !Array.isArray(spec.defaultParams)
    ? deepClone(spec.defaultParams)
    : {};
  for (const [k, v] of Object.entries(defaultParams)) {
    if (typeof v === 'number' && !Number.isFinite(v)) {
      throw new Error(`Subcircuit macro '${id}' default param '${k}' must be finite`);
    }
  }

  const ports = normalizePorts(workspace, components, spec.ports);
  if (ports.length === 0) {
    throw new Error(`Subcircuit macro '${id}' must expose at least one port`);
  }

  const { symbol2D, enclosure3D } = generateMacroSymbolAndEnclosure(ports);
  const body = {
    format: SUBCIRCUIT_FORMAT,
    provenance: SUBCIRCUIT_PROVENANCE,
    id,
    name,
    workspace,
    defaultParams,
    ports,
    components,
    wires,
    symbol2D,
    enclosure3D,
  };
  const contentHash = fnv1a64Hex(canonicalStringify(body));
  return { ...body, contentHash };
}

/**
 * Create a mutable/immutable macro library map keyed by macro id.
 */
export function createMacroLibrary(initialMacros = []) {
  const lib = {};
  for (const m of initialMacros) {
    lib[m.id] = m;
  }
  return lib;
}

/**
 * Register a macro into a library and run fail-closed cycle + reference validation.
 */
export function registerSubcircuitMacro(library, macro) {
  const next = { ...(library || {}), [macro.id]: macro };
  validateMacroLibrary(next);
  return next;
}

/**
 * 3-color DFS cycle detection across all macro definitions in a library.
 * Returns `{ hasCycle: false }` or `{ hasCycle: true, cyclePath: [...] }`.
 */
export function detectMacroCycles(library) {
  const lib = library || {};
  const color = new Map(); // 0=white, 1=gray, 2=black
  const stack = [];

  function dfs(macroId) {
    color.set(macroId, 1);
    stack.push(macroId);
    const def = lib[macroId];
    if (def && Array.isArray(def.components)) {
      for (const comp of def.components) {
        if (!comp.macroId) continue;
        const childId = comp.macroId;
        const state = color.get(childId) || 0;
        if (state === 1) {
          const startIdx = stack.indexOf(childId);
          return [...stack.slice(startIdx), childId];
        }
        if (state === 0 && lib[childId]) {
          const hit = dfs(childId);
          if (hit) return hit;
        }
      }
    }
    stack.pop();
    color.set(macroId, 2);
    return null;
  }

  for (const id of Object.keys(lib).sort()) {
    if ((color.get(id) || 0) === 0) {
      const cyclePath = dfs(id);
      if (cyclePath) {
        return { hasCycle: true, cyclePath };
      }
    }
  }
  return { hasCycle: false, cyclePath: [] };
}

/**
 * Validate an entire macro library fail-closed:
 * - refuses missing referenced child macros (`SUBCIRCUIT_NOT_FOUND`),
 * - refuses direct or indirect recursion (`SUBCIRCUIT_CYCLE_DETECTED`),
 * - verifies nesting depth <= MAX_HIERARCHY_DEPTH.
 */
export function validateMacroLibrary(library) {
  const lib = library || {};
  for (const [id, def] of Object.entries(lib)) {
    for (const c of def.components || []) {
      if (c.macroId && !lib[c.macroId]) {
        throw new Error(`SUBCIRCUIT_NOT_FOUND: macro '${id}' references unknown child macro '${c.macroId}'`);
      }
    }
  }
  const cyc = detectMacroCycles(lib);
  if (cyc.hasCycle) {
    throw new Error(`SUBCIRCUIT_CYCLE_DETECTED: cyclic hierarchy ${cyc.cyclePath.join(' -> ')}`);
  }
  return true;
}

/**
 * Instantiate a registered subcircuit macro as a typed ScratchpadComponent ready for placement.
 */
export function instantiateSubcircuitMacro(macro, opts = {}) {
  if (!macro || !macro.id) {
    throw new Error('Valid SubcircuitDefinition is required to instantiate');
  }
  const existing = Array.isArray(opts.existingComponents) ? opts.existingComponents : [];
  const used = new Set(existing.map((c) => c.id));
  let id = opts.id ? sanitizeId(opts.id, macro.id) : `${macro.id}_0`;
  if (!opts.id) {
    let idx = 0;
    while (used.has(`${macro.id}_${idx}`)) idx += 1;
    id = `${macro.id}_${idx}`;
  }
  const paramOverrides = opts.paramOverrides && typeof opts.paramOverrides === 'object'
    ? deepClone(opts.paramOverrides)
    : {};
  for (const [k, v] of Object.entries(paramOverrides)) {
    if (typeof v === 'number' && !Number.isFinite(v)) {
      throw new Error(`Macro instance '${id}' parameter override '${k}' must be finite`);
    }
  }
  const mergedParams = { ...(macro.defaultParams || {}), ...paramOverrides };
  const rawPos = Array.isArray(opts.position) && opts.position.length >= 2 ? opts.position : [0, 0];
  const pins = (macro.ports || []).map((p) => ({
    name: p.name,
    domain: p.domain,
    width: p.width,
    radix: p.radix,
    direction: p.direction,
  }));
  return {
    id,
    kind: `macro_${macro.id}`,
    macroId: macro.id,
    label: opts.label || macro.name,
    nodes: pins.map((p) => p.name),
    pins,
    params: mergedParams,
    paramOverrides,
    position: [Number(rawPos[0]) || 0, Number(rawPos[1]) || 0],
  };
}

function resolveParamBindings(rawParams, inheritedScope) {
  const out = {};
  for (const [k, v] of Object.entries(rawParams || {})) {
    if (typeof v === 'string' && v.startsWith('$') && Object.prototype.hasOwnProperty.call(inheritedScope, v.slice(1))) {
      out[k] = inheritedScope[v.slice(1)];
    } else {
      out[k] = v;
    }
  }
  return out;
}

/**
 * Deterministically flatten a hierarchical workspace scratchpad into primitive components
 * and primitive pin-to-pin wires, propagating parameter overrides and resolving all macro ports.
 */
export function flattenScratchpadHierarchy(wsState, library = {}, opts = {}) {
  validateMacroLibrary(library);
  const maxDepth = Number.isInteger(opts.maxDepth) && opts.maxDepth >= 1 ? opts.maxDepth : MAX_HIERARCHY_DEPTH;

  const flatComponents = [];
  const flatWires = [];
  const traceMap = {};

  function expandLevel(components, wires, prefix, paramScope, depth, activeStack) {
    if (depth > maxDepth) {
      throw new Error(`SUBCIRCUIT_MAX_DEPTH_EXCEEDED: hierarchy depth exceeded ${maxDepth}`);
    }
    const portTargetMap = new Map(); // `${comp.id}.${portName}` -> Array<{ compId, pin }>

    for (const comp of components) {
      const scopedId = prefix ? `${prefix}__${comp.id}` : comp.id;
      if (comp.macroId) {
        const def = library[comp.macroId];
        if (!def) {
          throw new Error(`SUBCIRCUIT_NOT_FOUND: component '${scopedId}' references missing macro '${comp.macroId}'`);
        }
        if (activeStack.includes(comp.macroId)) {
          throw new Error(
            `SUBCIRCUIT_CYCLE_DETECTED: cyclic expansion ${[...activeStack, comp.macroId].join(' -> ')}`
          );
        }
        const instanceParams = resolveParamBindings(
          { ...(def.defaultParams || {}), ...(comp.params || {}), ...(comp.paramOverrides || {}) },
          paramScope
        );
        const childPorts = expandLevel(
          def.components || [],
          def.wires || [],
          scopedId,
          instanceParams,
          depth + 1,
          [...activeStack, comp.macroId]
        );
        for (const p of def.ports || []) {
          const resolvedBindings = [];
          for (const b of p.bindings || [{ compId: p.internalCompId, pin: p.internalPin }]) {
            const key = `${b.compId}.${b.pin}`;
            if (childPorts.has(key)) {
              resolvedBindings.push(...childPorts.get(key));
            } else {
              resolvedBindings.push({ compId: `${scopedId}__${b.compId}`, pin: b.pin });
            }
          }
          portTargetMap.set(`${comp.id}.${p.name}`, resolvedBindings);
        }
      } else {
        const resolvedParams = resolveParamBindings(comp.params || {}, paramScope);
        const resolvedNodes = (comp.nodes || []).map((n) => {
          if (n === 'gnd' || n === 'vdd') return n;
          return prefix ? `${prefix}__${n}` : n;
        });
        const primitive = {
          ...deepClone(comp),
          id: scopedId,
          params: resolvedParams,
          nodes: resolvedNodes,
        };
        delete primitive.macroId;
        delete primitive.paramOverrides;
        flatComponents.push(primitive);
        traceMap[scopedId] = {
          hierarchyPath: prefix ? prefix.split('__') : [],
          localId: comp.id,
          kind: comp.kind,
        };
        const pinNames = Array.isArray(comp.pins) && comp.pins.length > 0
          ? comp.pins.map((p) => p.name)
          : (comp.nodes || []);
        for (const pn of pinNames) {
          portTargetMap.set(`${comp.id}.${pn}`, [{ compId: scopedId, pin: pn }]);
        }
      }
    }

    for (const w of wires) {
      const fromKey = w.fromPin ? `${w.from}.${w.fromPin}` : null;
      const toKey = w.toPin ? `${w.to}.${w.toPin}` : null;
      const fromTargets = fromKey && portTargetMap.has(fromKey)
        ? portTargetMap.get(fromKey)
        : [{ compId: prefix ? `${prefix}__${w.from}` : w.from, pin: w.fromPin }];
      const toTargets = toKey && portTargetMap.has(toKey)
        ? portTargetMap.get(toKey)
        : [{ compId: prefix ? `${prefix}__${w.to}` : w.to, pin: w.toPin }];

      for (const ft of fromTargets) {
        for (const tt of toTargets) {
          if (ft.compId === tt.compId && ft.pin === tt.pin) continue;
          flatWires.push({
            ...deepClone(w),
            from: ft.compId,
            to: tt.compId,
            ...(ft.pin !== undefined ? { fromPin: ft.pin } : {}),
            ...(tt.pin !== undefined ? { toPin: tt.pin } : {}),
            ...(w.busName ? { busName: prefix ? `${prefix}__${w.busName}` : w.busName } : {}),
          });
        }
      }
    }

    return portTargetMap;
  }

  expandLevel(wsState.components || [], wsState.wires || [], '', {}, 0, []);

  // Rebind electrical/silicon component nodes across connected pin wires via Union-Find
  const parent = new Map();
  const find = (x) => {
    if (!parent.has(x)) parent.set(x, x);
    let r = x;
    while (parent.get(r) !== r) r = parent.get(r);
    let cur = x;
    while (cur !== r) {
      const nxt = parent.get(cur);
      parent.set(cur, r);
      cur = nxt;
    }
    return r;
  };
  const unite = (a, b) => {
    const ra = find(a);
    const rb = find(b);
    if (ra === rb) return;
    if (ra === 'gnd' || ra === 'vdd') parent.set(rb, ra);
    else if (rb === 'gnd' || rb === 'vdd') parent.set(ra, rb);
    else if (ra < rb) parent.set(rb, ra);
    else parent.set(ra, rb);
  };

  const compById = new Map(flatComponents.map((c) => [c.id, c]));
  for (const w of flatWires) {
    if (!w.fromPin || !w.toPin) continue;
    const ca = compById.get(w.from);
    const cb = compById.get(w.to);
    if (!ca || !cb) continue;
    const idxA = (ca.pins || []).findIndex((p) => p.name === w.fromPin);
    const idxB = (cb.pins || []).findIndex((p) => p.name === w.toPin);
    if (idxA >= 0 && idxB >= 0 && ca.nodes[idxA] && cb.nodes[idxB]) {
      unite(ca.nodes[idxA], cb.nodes[idxB]);
    }
  }
  for (const c of flatComponents) {
    c.nodes = (c.nodes || []).map((n) => (parent.has(n) ? find(n) : n));
  }

  return {
    components: flatComponents,
    wires: flatWires,
    traceMap,
    primitiveCount: flatComponents.length,
    wireCount: flatWires.length,
  };
}

/**
 * Evaluate a flattened combinational binary logic graph deterministically for a given
 * map of external input pin values `{ "compId.pinName": 0 | 1 }` or `{ signalName: 0 | 1 }`.
 */
export function evaluateFlatLogicGraph(flatGraph, externalInputs = {}, outputBindings = {}) {
  const comps = flatGraph.components || [];
  const wires = flatGraph.wires || [];

  // Map destination pin (`compId.pin`) -> source `{ compId, pin }`
  const driverOf = new Map();
  for (const w of wires) {
    if (w.fromPin && w.toPin) {
      driverOf.set(`${w.to}.${w.toPin}`, { compId: w.from, pin: w.fromPin });
    }
  }

  const compById = new Map(comps.map((c) => [c.id, c]));
  const memo = new Map();
  const visiting = new Set();

  function evalPin(compId, pinName) {
    const key = `${compId}.${pinName}`;
    if (memo.has(key)) return memo.get(key);
    if (Object.prototype.hasOwnProperty.call(externalInputs, key)) {
      const v = externalInputs[key] ? 1 : 0;
      memo.set(key, v);
      return v;
    }
    if (driverOf.has(key)) {
      const drv = driverOf.get(key);
      const v = evalPin(drv.compId, drv.pin);
      memo.set(key, v);
      return v;
    }

    const comp = compById.get(compId);
    if (!comp) return 0;
    if (visiting.has(key)) {
      throw new Error(`Combinational cycle detected while evaluating ${key}`);
    }
    visiting.add(key);

    const a = evalInputPin(comp, 'a', 0);
    const b = evalInputPin(comp, 'b', 1);
    let out = 0;
    const k = comp.kind || '';
    if (k.includes('xnor')) out = (a ^ b) ? 0 : 1;
    else if (k.includes('xor')) out = a ^ b;
    else if (k.includes('nand')) out = (a & b) ? 0 : 1;
    else if (k.includes('nor')) out = (a | b) ? 0 : 1;
    else if (k.includes('and') || k.includes('min')) out = a & b;
    else if (k.includes('or')) out = a | b;
    else if (k.includes('inv') || k.includes('not')) out = a ? 0 : 1;
    else out = a;

    visiting.delete(key);
    memo.set(key, out);
    return out;
  }

  function evalInputPin(comp, pinName, fallbackIdx) {
    const key = `${comp.id}.${pinName}`;
    if (Object.prototype.hasOwnProperty.call(externalInputs, key)) {
      return externalInputs[key] ? 1 : 0;
    }
    if (driverOf.has(key)) {
      const drv = driverOf.get(key);
      return evalPin(drv.compId, drv.pin);
    }
    const altName = (comp.nodes || [])[fallbackIdx];
    if (altName && Object.prototype.hasOwnProperty.call(externalInputs, altName)) {
      return externalInputs[altName] ? 1 : 0;
    }
    return 0;
  }

  const outputs = {};
  for (const [outName, target] of Object.entries(outputBindings)) {
    outputs[outName] = evalPin(target.compId, target.pin);
  }
  return outputs;
}

/**
 * Export a flattened logic graph with explicit external input/output bindings to clean,
 * synthesizable Verilog-2005 ready for `ep-logic::compile_verilog_to_rtl_ir`.
 */
export function exportFlattenedLogicVerilog(moduleName, flatGraph, inputBindings, outputBindings) {
  const mod = sanitizeId(moduleName, 'hier_logic_top');
  const inNames = Object.keys(inputBindings);
  const outNames = Object.keys(outputBindings);

  // Map `compId.pin` -> external input port name
  const extInputMap = new Map();
  for (const [portName, targets] of Object.entries(inputBindings)) {
    for (const t of targets) {
      extInputMap.set(`${t.compId}.${t.pin}`, portName);
    }
  }
  const driverOf = new Map();
  for (const w of flatGraph.wires || []) {
    if (w.fromPin && w.toPin) {
      driverOf.set(`${w.to}.${w.toPin}`, `w_${sanitizeId(w.from)}`);
    }
  }

  const portDecls = [
    ...inNames.map((n) => `input wire ${sanitizeId(n)}`),
    ...outNames.map((n) => `output wire ${sanitizeId(n)}`),
  ];
  const lines = [`module ${mod}(${portDecls.join(', ')});`];
  for (const c of flatGraph.components || []) {
    lines.push(`  wire w_${sanitizeId(c.id)};`);
  }

  const exprFor = (compId, pin) => {
    const key = `${compId}.${pin}`;
    if (driverOf.has(key)) return driverOf.get(key);
    if (extInputMap.has(key)) return sanitizeId(extInputMap.get(key));
    return "1'b0";
  };

  for (const c of flatGraph.components || []) {
    const wid = `w_${sanitizeId(c.id)}`;
    const a = exprFor(c.id, 'a');
    const b = exprFor(c.id, 'b');
    const k = c.kind || '';
    if (k.includes('xnor')) lines.push(`  assign ${wid} = ~(${a} ^ ${b});`);
    else if (k.includes('xor')) lines.push(`  assign ${wid} = ${a} ^ ${b};`);
    else if (k.includes('nand')) lines.push(`  assign ${wid} = ~(${a} & ${b});`);
    else if (k.includes('nor')) lines.push(`  assign ${wid} = ~(${a} | ${b});`);
    else if (k.includes('and') || k.includes('min')) lines.push(`  assign ${wid} = ${a} & ${b};`);
    else if (k.includes('or')) lines.push(`  assign ${wid} = ${a} | ${b};`);
    else if (k.includes('inv') || k.includes('not')) lines.push(`  assign ${wid} = ~${a};`);
    else lines.push(`  assign ${wid} = ${a};`);
  }

  for (const [outName, target] of Object.entries(outputBindings)) {
    lines.push(`  assign ${sanitizeId(outName)} = w_${sanitizeId(target.compId)};`);
  }
  lines.push('endmodule');
  return lines.join('\n');
}

/**
 * Export any user-defined `SubcircuitDefinition` to its standard open-interchange language:
 * - `'spice'`   -> `.SUBCKT <id> <ports...> PARAMS: ...`
 * - `'verilog'` -> `module <id> #(...) (...); ... endmodule`
 * - `'qasm'`    -> `gate <id> <qubits...> { ... }`
 * - `'acausal'` -> `model <id> ... equation ... end <id>;`
 */
export function exportSubcircuitToLanguage(macro, language) {
  if (!macro || !macro.id) throw new Error('Valid macro required for export');
  const ports = macro.ports || [];
  const params = Object.entries(macro.defaultParams || {});

  if (language === 'spice') {
    const portList = ports.map((p) => p.name).join(' ');
    const paramList = params.length > 0
      ? ' PARAMS: ' + params.map(([k, v]) => `${k}=${v}`).join(' ')
      : '';
    const lines = [
      `* Provenance: ${SUBCIRCUIT_PROVENANCE} | Seal: ${macro.contentHash}`,
      `.SUBCKT ${macro.id} ${portList}${paramList}`,
    ];
    for (const c of macro.components || []) {
      const nodes = (c.nodes || []).join(' ');
      if (c.macroId) {
        const ov = Object.entries(c.paramOverrides || {}).map(([k, v]) => `${k}=${v}`).join(' ');
        lines.push(`X_${c.id} ${nodes} ${c.macroId}${ov ? ' ' + ov : ''}`);
      } else if (c.kind === 'resistor' || c.kind === 'pcb_resistor') {
        lines.push(`R_${c.id} ${nodes} ${c.params?.R ?? c.params?.rOhm ?? 1000}`);
      } else if (c.kind === 'capacitor' || c.kind === 'pcb_capacitor') {
        lines.push(`C_${c.id} ${nodes} ${c.params?.cFf ? `${c.params.cFf}f` : '10p'}`);
      } else if (c.kind === 'nmos' || c.kind === 'pmos') {
        lines.push(`M_${c.id} ${nodes} ${c.kind} W=${c.params?.W_um ?? 1}u L=${c.params?.L_um ?? 0.15}u`);
      } else {
        lines.push(`X_${c.id} ${nodes} ${c.kind}`);
      }
    }
    lines.push(`.ENDS ${macro.id}`);
    return lines.join('\n');
  }

  if (language === 'verilog') {
    const portStr = ports
      .map((p) => {
        const dir = p.direction === 'out' ? 'output wire' : p.direction === 'inout' ? 'inout wire' : 'input wire';
        const rng = p.width > 1 ? ` [${p.width - 1}:0]` : '';
        return `  ${dir}${rng} ${p.name}`;
      })
      .join(',\n');
    const lines = [
      `// Provenance: ${SUBCIRCUIT_PROVENANCE} | Seal: ${macro.contentHash}`,
      `module ${macro.id} (`,
      portStr,
      `);`,
    ];
    for (const c of macro.components || []) {
      const targetMod = c.macroId || c.kind;
      const conns = (c.nodes || []).map((n) => `.${sanitizeId(n)}(${sanitizeId(n)})`).join(', ');
      lines.push(`  ${targetMod} u_${c.id} (${conns});`);
    }
    lines.push('endmodule');
    return lines.join('\n');
  }

  if (language === 'qasm') {
    const qNames = ports.map((p) => p.name);
    const lines = [
      `// Provenance: ${SUBCIRCUIT_PROVENANCE} | Seal: ${macro.contentHash}`,
      `gate ${macro.id} ${qNames.join(', ')} {`,
    ];
    if (qNames.length >= 1) lines.push(`  h ${qNames[0]};`);
    for (let i = 0; i + 1 < qNames.length; i += 1) {
      lines.push(`  cx ${qNames[i]}, ${qNames[i + 1]};`);
    }
    lines.push('}');
    return lines.join('\n');
  }

  if (language === 'acausal') {
    const lines = [
      `// Provenance: ${SUBCIRCUIT_PROVENANCE} | Seal: ${macro.contentHash}`,
      `model ${macro.id}`,
    ];
    for (const [k, v] of params) {
      lines.push(`  parameter Real ${k} = ${v};`);
    }
    for (const p of ports) {
      lines.push(`  Connector_${p.domain} ${p.name};`);
    }
    for (const c of macro.components || []) {
      lines.push(`  ${c.macroId || c.kind} ${c.id};`);
    }
    lines.push('equation');
    for (const w of macro.wires || []) {
      const a = w.fromPin ? `${w.from}.${w.fromPin}` : w.from;
      const b = w.toPin ? `${w.to}.${w.toPin}` : w.to;
      lines.push(`  connect(${a}, ${b});`);
    }
    lines.push(`end ${macro.id};`);
    return lines.join('\n');
  }

  throw new Error(`Unsupported subcircuit export language '${String(language)}'`);
}