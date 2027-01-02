// @ts-check
/**
 * WP-1.3 — `.eplab` project persistence (Save / Open / Auto-save).
 *
 * Implements `docs/master-plan/schemas/eplab-project.schema.json`:
 *  - serialize the four workspaces (components / wires / probes / quantum
 *    circuit) plus the committed session slice into the versioned container,
 *  - SHA-256 seal over the canonical payload + `referenceLibraryLockedAt`
 *    snapshot (the MANIFEST `generatedAt` at save time), recomputed on every
 *    mutation batch (explicit save AND every auto-save tick),
 *  - fail-closed Open: schema validation + exact seal re-hash + library
 *    snapshot check — a corrupt or tampered `.eplab` is refused with the
 *    precise mismatch reason; state is never partially applied.
 *
 * Runtime surfaces:
 *  - desktop (Tauri shell detected): native save/open dialogs via the WP-1.1
 *    `desktopBridge.openNativeFileDialog`, then file bytes through the
 *    feature-detected `__TAURI__.fs` surface; when the shell does not expose
 *    an fs surface yet the transport degrades to the web one with an honest
 *    status (same policy as WP-1.1's typed bridge).
 *  - web (`npm run dev`, `vite preview`, Playwright): explicit save →
 *    `.eplab` download; open → file input upload; auto-save → localStorage.
 *
 * This module is deliberately IMPORT-FREE pure JavaScript with JSDoc types:
 * the same bytes typecheck as TypeScript for the app bundle and are imported
 * verbatim by `tests/wp13-eplab-project.test.mjs` on Node 20/22/24 (data-URL
 * import) — the tests and the app can never drift. `@ts-nocheck` keeps
 * `tsc` quiet about the (intentional) lack of syntax-level annotations:
 * types are specified in JSDoc and the runtime behavior is sealed by the
 * WP-1.3 unit + Playwright suites.
 *
 * Transient tool state (activeTool, placingKind, pendingWireFrom, hover,
 * cursor, live probe samples, physics/quantum telemetry) is never serialized:
 * auto-save serializes the current *committed* state only (PHASE_01 failure
 * mode: "Auto-save races with undo/redo → auto-save serializes the current
 * committed history head only").
 */

/** Schema format const (`eplab-project.schema.json`). */
export const EPLAB_FORMAT = 'invention-lab/eplab-project/1';

/** localStorage key for the 30 s / blur auto-save (web transport). */
export const AUTOSAVE_KEY = 'eplab.autosave.v1';

/** Workspace ids in the container (schema enum, fixed order for round-trips). */
export const WORKSPACE_IDS = ['quantum', 'silicon', 'logic', 'soc', 'board', 'multiphysics', 'library'];
export const LEGACY_V6_WORKSPACE_IDS = ['quantum', 'silicon', 'logic', 'soc', 'board', 'library'];
export const LEGACY_V5_WORKSPACE_IDS = ['quantum', 'silicon', 'logic', 'soc', 'library'];
export const LEGACY_V4_WORKSPACE_IDS = ['quantum', 'silicon', 'soc', 'library'];

/**
 * Validation failure — thrown, never returned as a partial state.
 * The `message` is the precise fail-closed reason shown in the UI.
 */
export class EplabValidationError extends Error {
  /** @param {string} message */
  constructor(message) {
    super(message);
    this.name = 'EplabValidationError';
  }
}

/**
 * Deterministic JSON with recursively sorted object keys — the canonical
 * byte form the seal hashes. Two structurally equal objects always seal to
 * the same digest regardless of insertion order.
 * @param {unknown} value
 * @returns {string}
 */
export function canonicalJson(value) {
  if (value === null || typeof value !== 'object') return JSON.stringify(value);
  if (Array.isArray(value)) return '[' + value.map((v) => canonicalJson(v)).join(',') + ']';
  const keys = Object.keys(value).sort();
  return '{' + keys.map((k) => JSON.stringify(k) + ':' + canonicalJson(/** @type {Record<string, unknown>} */ (value)[k])).join(',') + '}';
}

/**
 * SHA-256 hex of a UTF-8 string (WebCrypto — browser and Node ≥ 20).
 * @param {string} text
 * @returns {Promise<string>}
 */
export async function sha256Hex(text) {
  const subtle = globalThis.crypto && globalThis.crypto.subtle;
  if (!subtle) throw new EplabValidationError('SHA-256 unavailable: no WebCrypto subtle surface in this runtime');
  const bytes = new TextEncoder().encode(text);
  const digest = await subtle.digest('SHA-256', bytes);
  return Array.from(new Uint8Array(digest))
    .map((b) => b.toString(16).padStart(2, '0'))
    .join('');
}

/**
 * The payload slice the seal covers — every container property except
 * `integrity` itself, in the fixed closed property set.
 * @param {Record<string, unknown>} project
 * @returns {Record<string, unknown>}
 */
export function sealPayloadOf(project) {
  return {
    format: project.format,
    formatVersion: project.formatVersion,
    createdAt: project.createdAt,
    modifiedAt: project.modifiedAt,
    name: project.name,
    workspaces: project.workspaces,
    experiments: project.experiments,
    autoSave: project.autoSave,
    session: project.session,
  };
}

/** PBR-free committed-state snapshot handed to `buildEplabProject`. */
/** @param {any} state @param {Array<{ from: string, to: string }>} wires */
export function snapshotFromState(state, wires) {
  /** @type {Record<string, { components: any[], wires: Array<{ from: string, to: string }> }>} */
  const workspaceScratchpads = {};
  if (state && state.scratchpad && typeof state.scratchpad === 'object') {
    for (const wsId of ['quantum', 'logic', 'soc', 'board']) {
      const entry = state.scratchpad[wsId];
      if (!entry || typeof entry !== 'object') continue;
      const comps = Array.isArray(entry.components) ? entry.components : [];
      const wsWires = Array.isArray(entry.wires) ? entry.wires : [];
      if (comps.length > 0 || wsWires.length > 0) {
        workspaceScratchpads[wsId] = { components: comps, wires: wsWires };
      }
    }
  }
  return {
    components: state.sandboxComponents,
    wires,
    ...(Object.keys(workspaceScratchpads).length > 0 ? { workspaceScratchpads } : {}),
    probes: state.probes.map((/** @type {any} */ p) => ({ targetId: p.targetId, color: p.color })),
    quantum: {
      pulses: {
        amplitude: state.pulseParams.amplitude,
        sigmaNs: state.pulseParams.sigmaNs,
        beta: state.pulseParams.beta,
      },
      modality: state.bay1Mode,
    },
    logic: state.logic
      ? {
          family: state.logic.family,
          customRadix: state.logic.customRadix,
          ...(state.logic.customAlphabet ? { customAlphabet: state.logic.customAlphabet } : {}),
          ...(Array.isArray(state.logic.customOperators) && state.logic.customOperators.length > 0
            ? { customOperators: state.logic.customOperators }
            : {}),
          gates: state.logic.gates,
          wires: state.logic.wires,
          inputs: state.logic.inputs,
          customIcs: state.logic.customIcs,
          instantiatedIcs: state.logic.instantiatedIcs,
          selectedIcId: state.logic.selectedIcId,
          alu: state.logic.alu,
        }
      : null,
    board: state.board
      ? {
          viewMode: state.board.viewMode,
          supplyV: state.board.supplyV,
          components: state.board.components,
          jumpers: state.board.jumpers,
          selectedProbeNet: state.board.selectedProbeNet,
          ...(state.board.pcbAssembly ? { pcbAssembly: state.board.pcbAssembly } : {}),
          ...(state.board.workspaceSources ? { workspaceSources: state.board.workspaceSources } : {}),
          ...(state.board.schematicPositions && Object.keys(state.board.schematicPositions).length > 0
            ? { schematicPositions: state.board.schematicPositions }
            : {}),
        }
      : null,
    ...(state.studioConfigs && Object.keys(state.studioConfigs).length > 0
      ? { studioConfigs: state.studioConfigs }
      : {}),
    experiments: state.quantumExp && state.quantumExp.bundle ? [state.quantumExp.bundle] : [],
    session: {
      workspace: state.workspace,
      vddSlider: state.vddSlider,
      drivePowerMW: state.drivePowerMW,
      bay1Mode: state.bay1Mode,
      npuAttached: state.npuAttached,
      peelDepth: state.peelDepth,
      sandboxOpen: state.sandboxOpen,
      activeBay: state.activeBay,
    },
  };
}

/**
 * Extract the Manhattan traces from the rendered sandbox group — trace mesh
 * names are `trace-<fromId>-<toId>` (world.ts `addManhattanTrace`).
 * Accepts any object with `getObjectByName` (a THREE.Group in the app).
 * @param {{ getObjectByName?: (name: string) => { name?: string, children?: Array<{ name?: string }> } | undefined } | null | undefined} group
 * @returns {Array<{ from: string, to: string }>}
 */
export function wiresFromSandboxGroup(group) {
  const sandbox = group && typeof group.getObjectByName === 'function' ? group.getObjectByName('sandbox-group') : null;
  /** @type {Array<{ from: string, to: string }>} */
  const wires = [];
  const seen = new Set();
  if (!sandbox || !Array.isArray(sandbox.children)) return wires;
  for (const child of sandbox.children) {
    const name = typeof child.name === 'string' ? child.name : '';
    if (!name.startsWith('trace-')) continue;
    const rest = name.slice('trace-'.length);
    const sep = rest.indexOf('-');
    if (sep <= 0 || sep === rest.length - 1) continue;
    const from = rest.slice(0, sep);
    const to = rest.slice(sep + 1);
    const key = from + '->' + to;
    if (seen.has(key)) continue;
    seen.add(key);
    wires.push({ from, to });
  }
  return wires;
}

/**
 * Build a sealed `.eplab` container from a committed-state snapshot.
 * The seal covers the canonical payload bytes (closed property set) —
 * recomputed on EVERY mutation batch (explicit save and auto-save alike).
 *
 * @param {ReturnType<typeof snapshotFromState>} snapshot
 * @param {{ name: string, nowIso?: string, createdAtIso?: string, referenceLibraryLockedAt: string, autoSave?: boolean }} opts
 * @returns {Promise<{ project: Record<string, unknown>, payloadSHA256: string, bytes: string }>}
 */
export async function buildEplabProject(snapshot, opts) {
  const nowIso = opts.nowIso || new Date().toISOString();
  const name = typeof opts.name === 'string' && opts.name.length > 0 ? opts.name : 'untitled';
  if (name.length > 120) throw new EplabValidationError('project name exceeds the 120-character schema limit');
  if (typeof opts.referenceLibraryLockedAt !== 'string' || opts.referenceLibraryLockedAt.length === 0) {
    throw new EplabValidationError('referenceLibraryLockedAt snapshot (MANIFEST generatedAt) is required to seal a project');
  }

  const components = Array.isArray(snapshot.components) ? snapshot.components : [];
  const wsScratch =
    snapshot.workspaceScratchpads && isPlainObject(snapshot.workspaceScratchpads)
      ? snapshot.workspaceScratchpads
      : null;
  const workspaces = WORKSPACE_IDS.map((id) => ({
    id,
    components:
      id === 'silicon'
        ? components
        : wsScratch && wsScratch[id] && Array.isArray(wsScratch[id].components)
          ? wsScratch[id].components
          : [],
    wires:
      id === 'silicon'
        ? snapshot.wires || []
        : wsScratch && wsScratch[id] && Array.isArray(wsScratch[id].wires)
          ? wsScratch[id].wires
          : [],
    probes: id === 'silicon' ? snapshot.probes.map((/** @type {{ targetId: string, color: string }} */ p) => p.targetId + '|' + p.color) : [],
    ...(id === 'quantum' ? { quantumCircuit: snapshot.quantum } : {}),
    ...(id === 'logic' && snapshot.logic ? { logicCircuit: snapshot.logic } : {}),
    ...(id === 'board' && snapshot.board ? { boardCircuit: snapshot.board } : {}),
    ...(id === 'quantum' && snapshot.studioConfigs && snapshot.studioConfigs.quantum
      ? { studioConfig: snapshot.studioConfigs.quantum }
      : {}),
    ...(id === 'silicon' && snapshot.studioConfigs && snapshot.studioConfigs.tapeout
      ? { studioConfig: snapshot.studioConfigs.tapeout }
      : {}),
    ...(id === 'soc' && snapshot.studioConfigs && snapshot.studioConfigs.chip
      ? { studioConfig: snapshot.studioConfigs.chip }
      : {}),
    ...(id === 'board' && snapshot.studioConfigs && (snapshot.studioConfigs.arduino || snapshot.studioConfigs.mixedSignal)
      ? {
          studioConfig: {
            ...(snapshot.studioConfigs.arduino ? { arduino: snapshot.studioConfigs.arduino } : {}),
            ...(snapshot.studioConfigs.mixedSignal ? { mixedSignal: snapshot.studioConfigs.mixedSignal } : {}),
          },
        }
      : {}),
    ...(id === 'library' && snapshot.studioConfigs && snapshot.studioConfigs.coInventor
      ? { studioConfig: snapshot.studioConfigs.coInventor }
      : {}),
  }));

  const project = {
    format: EPLAB_FORMAT,
    formatVersion: 1,
    createdAt: opts.createdAtIso || nowIso,
    modifiedAt: nowIso,
    name,
    workspaces,
    experiments: Array.isArray(snapshot.experiments) ? snapshot.experiments : [],
    autoSave: opts.autoSave !== false,
    session: snapshot.session,
    integrity: /** @type {{ payloadSHA256: string, algorithm: string, referenceLibraryLockedAt: string } | null} */ (null),
  };
  const payload = sealPayloadOf(project);
  const payloadSHA256 = await sha256Hex(canonicalJson(payload));
  project.integrity = {
    payloadSHA256,
    algorithm: 'SHA-256',
    referenceLibraryLockedAt: opts.referenceLibraryLockedAt,
  };
  return { project, payloadSHA256, bytes: canonicalJson(project) };
}

// ---------------------------------------------------------------------------
// Validation — fail closed, ordered checks, precise reasons, never partial.
// (Closed property sets: stricter than the JSON Schema's open
// `additionalProperties`, so the seal covers every byte of meaning.)
// ---------------------------------------------------------------------------

/** @param {unknown} v @returns {v is Record<string, any>} */
function isPlainObject(v) {
  return v !== null && typeof v === 'object' && !Array.isArray(v);
}

/** @param {Record<string, unknown>} obj @param {string[]} allowed @param {string} where */
function requireClosedProps(obj, allowed, where) {
  for (const k of Object.keys(obj)) {
    if (!allowed.includes(k)) throw new EplabValidationError(`${where}: unexpected property "${k}" (closed container contract)`);
  }
}

/** @param {unknown} value @param {string} where */
function requireIsoDate(value, where) {
  if (typeof value !== 'string' || Number.isNaN(Date.parse(value)) || !/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(\.\d+)?Z$/.test(value)) {
    throw new EplabValidationError(`${where}: not an ISO date-time string`);
  }
}

/** @param {any} json */
function requireSealedContainer(json) {
  if (!isPlainObject(json)) throw new EplabValidationError('Open refused: file is not a JSON object');
  requireClosedProps(json, ['format', 'formatVersion', 'createdAt', 'modifiedAt', 'name', 'workspaces', 'experiments', 'autoSave', 'session', 'integrity'], 'container');
  if (json.format !== EPLAB_FORMAT) {
    throw new EplabValidationError(`Open refused: format "${String(json.format)}" is not ${EPLAB_FORMAT}`);
  }
  if (!Number.isInteger(json.formatVersion) || json.formatVersion < 1) {
    throw new EplabValidationError('Open refused: formatVersion must be an integer ≥ 1');
  }
  requireIsoDate(json.createdAt, 'createdAt');
  requireIsoDate(json.modifiedAt, 'modifiedAt');
  if (typeof json.name !== 'string' || json.name.length === 0 || json.name.length > 120) {
    throw new EplabValidationError('Open refused: name must be a non-empty string ≤ 120 chars');
  }
  if (
    !Array.isArray(json.workspaces) ||
    (json.workspaces.length !== WORKSPACE_IDS.length
      && json.workspaces.length !== LEGACY_V6_WORKSPACE_IDS.length
      && json.workspaces.length !== LEGACY_V5_WORKSPACE_IDS.length
      && json.workspaces.length !== LEGACY_V4_WORKSPACE_IDS.length)
  ) {
    throw new EplabValidationError(`Open refused: workspaces must list ${WORKSPACE_IDS.length} workspaces (or ${LEGACY_V6_WORKSPACE_IDS.length}/${LEGACY_V5_WORKSPACE_IDS.length}/${LEGACY_V4_WORKSPACE_IDS.length} legacy workspaces)`);
  }
  /** @type {string[]} */
  const seen = [];
  for (const ws of json.workspaces) {
    if (!isPlainObject(ws)) throw new EplabValidationError('Open refused: workspace entries must be objects');
    requireClosedProps(ws, ['id', 'components', 'wires', 'probes', 'quantumCircuit', 'logicCircuit', 'boardCircuit', 'studioConfig'], 'workspace');
    if (!WORKSPACE_IDS.includes(ws.id)) throw new EplabValidationError(`Open refused: unknown workspace id "${String(ws.id)}"`);
    if (seen.includes(ws.id)) throw new EplabValidationError(`Open refused: duplicate workspace "${ws.id}"`);
    seen.push(ws.id);
    if (!Array.isArray(ws.components)) throw new EplabValidationError(`Open refused: workspace ${ws.id} components must be an array`);
    for (const c of ws.components) {
      if (!isPlainObject(c)) throw new EplabValidationError(`Open refused: workspace ${ws.id} has a non-object component`);
      requireClosedProps(c, ['id', 'kind', 'params', 'nodes', 'position', 'label', 'pins', 'rotationDeg', 'mirroredX', 'backingSource', 'macroId', 'paramOverrides'], 'component');
      if (typeof c.id !== 'string' || !/^[a-z0-9_\-]+$/.test(c.id)) {
        throw new EplabValidationError(`Open refused: component id "${String(c.id)}" violates the schema pattern ^[a-z0-9_\\-]+$`);
      }
      if (typeof c.kind !== 'string' || c.kind.length === 0) throw new EplabValidationError(`Open refused: component ${c.id} has no kind`);
      if (c.params !== undefined && !isPlainObject(c.params)) throw new EplabValidationError(`Open refused: component ${c.id} params must be an object`);
      if (!Array.isArray(c.nodes) || c.nodes.some((/** @type {unknown} */ n) => typeof n !== 'string')) {
        throw new EplabValidationError(`Open refused: component ${c.id} nodes must be an array of strings`);
      }
      if (!Array.isArray(c.position) || c.position.length < 2 || c.position.length > 3 || c.position.some((/** @type {unknown} */ n) => typeof n !== 'number' || !Number.isFinite(n))) {
        throw new EplabValidationError(`Open refused: component ${c.id} position must be 2–3 finite numbers`);
      }
      if (c.label !== undefined && typeof c.label !== 'string') throw new EplabValidationError(`Open refused: component ${c.id} label must be a string`);
      if (c.pins !== undefined) {
        if (!Array.isArray(c.pins)) throw new EplabValidationError(`Open refused: component ${c.id} pins must be an array`);
        for (const p of c.pins) {
          if (!isPlainObject(p) || typeof p.name !== 'string' || typeof p.domain !== 'string' || !Number.isInteger(p.width) || p.width < 1) {
            throw new EplabValidationError(`Open refused: component ${c.id} has malformed typed pin entry`);
          }
        }
      }
      if (c.rotationDeg !== undefined && (typeof c.rotationDeg !== 'number' || !Number.isFinite(c.rotationDeg))) {
        throw new EplabValidationError(`Open refused: component ${c.id} rotationDeg must be a finite number`);
      }
      if (c.mirroredX !== undefined && typeof c.mirroredX !== 'boolean') {
        throw new EplabValidationError(`Open refused: component ${c.id} mirroredX must be a boolean`);
      }
      if (c.backingSource !== undefined && c.backingSource !== null && typeof c.backingSource !== 'string') {
        throw new EplabValidationError(`Open refused: component ${c.id} backingSource must be a string or null`);
      }
      if (c.macroId !== undefined && typeof c.macroId !== 'string') {
        throw new EplabValidationError(`Open refused: component ${c.id} macroId must be a string`);
      }
      if (c.paramOverrides !== undefined && !isPlainObject(c.paramOverrides)) {
        throw new EplabValidationError(`Open refused: component ${c.id} paramOverrides must be an object`);
      }
    }
    if (!Array.isArray(ws.wires)) throw new EplabValidationError(`Open refused: workspace ${ws.id} wires must be an array`);
    for (const w of ws.wires) {
      if (!isPlainObject(w) || typeof w.from !== 'string' || typeof w.to !== 'string') {
        throw new EplabValidationError(`Open refused: workspace ${ws.id} wires must be {from,to} string pairs`);
      }
    }
    if (!Array.isArray(ws.probes) || ws.probes.some((/** @type {unknown} */ p) => typeof p !== 'string')) {
      throw new EplabValidationError(`Open refused: workspace ${ws.id} probes must be an array of strings`);
    }
    if (ws.quantumCircuit !== undefined && !isPlainObject(ws.quantumCircuit)) {
      throw new EplabValidationError(`Open refused: workspace ${ws.id} quantumCircuit must be an object`);
    }
    if (ws.logicCircuit !== undefined && !isPlainObject(ws.logicCircuit)) {
      throw new EplabValidationError(`Open refused: workspace ${ws.id} logicCircuit must be an object`);
    }
    if (ws.boardCircuit !== undefined) {
      if (!isPlainObject(ws.boardCircuit)) {
        throw new EplabValidationError(`Open refused: workspace ${ws.id} boardCircuit must be an object`);
      }
      if (ws.boardCircuit.pcbAssembly !== undefined && ws.boardCircuit.pcbAssembly !== null) {
        const asm = ws.boardCircuit.pcbAssembly;
        if (!isPlainObject(asm) || !isPlainObject(asm.board) || !Array.isArray(asm.footprints)) {
          throw new EplabValidationError(`Open refused: workspace ${ws.id} boardCircuit.pcbAssembly must carry board and footprints[]`);
        }
      }
      if (ws.boardCircuit.workspaceSources !== undefined) {
        if (!isPlainObject(ws.boardCircuit.workspaceSources)) {
          throw new EplabValidationError(`Open refused: workspace ${ws.id} boardCircuit.workspaceSources must be a string map`);
        }
        for (const [k, v] of Object.entries(ws.boardCircuit.workspaceSources)) {
          if (typeof v !== 'string') {
            throw new EplabValidationError(`Open refused: workspace ${ws.id} boardCircuit.workspaceSources["${k}"] must be a string`);
          }
        }
      }
      if (ws.boardCircuit.schematicPositions !== undefined) {
        if (!isPlainObject(ws.boardCircuit.schematicPositions)) {
          throw new EplabValidationError(`Open refused: workspace ${ws.id} boardCircuit.schematicPositions must be a coordinate map`);
        }
        for (const [k, pt] of Object.entries(ws.boardCircuit.schematicPositions)) {
          if (!isPlainObject(pt) || typeof pt.x !== 'number' || !Number.isFinite(pt.x) || typeof pt.y !== 'number' || !Number.isFinite(pt.y)) {
            throw new EplabValidationError(`Open refused: workspace ${ws.id} boardCircuit.schematicPositions["${k}"] must carry finite {x, y}`);
          }
        }
      }
    }
    if (ws.studioConfig !== undefined && !isPlainObject(ws.studioConfig)) {
      throw new EplabValidationError(`Open refused: workspace ${ws.id} studioConfig must be an object`);
    }
  }
  if (json.experiments !== undefined) {
    if (!Array.isArray(json.experiments)) throw new EplabValidationError('Open refused: experiments must be an array');
    for (const e of json.experiments) {
      if (!isPlainObject(e) || typeof e.format !== 'string' || !e.format.startsWith('invention-lab/')) {
        throw new EplabValidationError('Open refused: experiment entries must carry an invention-lab format id');
      }
    }
  }
  if (json.autoSave !== undefined && typeof json.autoSave !== 'boolean') {
    throw new EplabValidationError('Open refused: autoSave must be a boolean');
  }
  if (!isPlainObject(json.session)) throw new EplabValidationError('Open refused: session slice must be an object');
  requireClosedProps(json.session, ['workspace', 'vddSlider', 'drivePowerMW', 'bay1Mode', 'npuAttached', 'peelDepth', 'sandboxOpen', 'activeBay'], 'session');
  if (!WORKSPACE_IDS.includes(json.session.workspace)) throw new EplabValidationError(`Open refused: session.workspace "${String(json.session.workspace)}" is not a workspace`);
  for (const key of ['vddSlider', 'drivePowerMW']) {
    if (typeof json.session[key] !== 'number' || !Number.isFinite(json.session[key])) {
      throw new EplabValidationError(`Open refused: session.${key} must be a finite number`);
    }
  }
  for (const key of ['npuAttached', 'sandboxOpen']) {
    if (typeof json.session[key] !== 'boolean') throw new EplabValidationError(`Open refused: session.${key} must be a boolean`);
  }
  if (!Number.isInteger(json.session.peelDepth) || json.session.peelDepth < 0 || json.session.peelDepth > 11) {
    throw new EplabValidationError('Open refused: session.peelDepth must be an integer in [0, 11]');
  }
  if (!Number.isInteger(json.session.activeBay) || json.session.activeBay < 0 || json.session.activeBay > 5) {
    throw new EplabValidationError('Open refused: session.activeBay must be an integer in [0, 5]');
  }
  if (!['fridge', 'mzi', 'tweezer'].includes(json.session.bay1Mode)) {
    throw new EplabValidationError('Open refused: session.bay1Mode must be fridge | mzi | tweezer');
  }
  const integrity = json.integrity;
  if (!isPlainObject(integrity)) throw new EplabValidationError('Open refused: integrity block missing — unsealed container');
  requireClosedProps(integrity, ['payloadSHA256', 'algorithm', 'referenceLibraryLockedAt'], 'integrity');
  if (typeof integrity.payloadSHA256 !== 'string' || !/^[a-f0-9]{64}$/.test(integrity.payloadSHA256)) {
    throw new EplabValidationError('Open refused: integrity.payloadSHA256 must be a 64-char lowercase hex digest');
  }
  if (integrity.algorithm !== undefined && integrity.algorithm !== 'SHA-256') {
    throw new EplabValidationError(`Open refused: integrity.algorithm "${String(integrity.algorithm)}" is not SHA-256`);
  }
  if (typeof integrity.referenceLibraryLockedAt !== 'string' || integrity.referenceLibraryLockedAt.length === 0) {
    throw new EplabValidationError('Open refused: integrity.referenceLibraryLockedAt snapshot missing — cannot bind the sealed reference library');
  }
}

/**
 * Validate a `.eplab` container and return the committed-state patch it
 * describes. FAIL-CLOSED: any schema, seal, or reference-library mismatch
 * throws `EplabValidationError` — callers must not touch state afterwards.
 *
 * @param {any} json parsed `.eplab` contents
 * @param {{ referenceLibraryLockedAt: string }} expected current MANIFEST generatedAt
 * @returns {Promise<{ state: Record<string, unknown>, wires: Array<{ from: string, to: string }>, name: string, payloadSHA256: string }>}
 */
export async function validateEplabProject(json, expected) {
  requireSealedContainer(json);
  const payload = sealPayloadOf(json);
  const actual = await sha256Hex(canonicalJson(payload));
  if (actual !== json.integrity.payloadSHA256) {
    throw new EplabValidationError(
      `Open refused: SHA-256 seal mismatch — payload hashes to ${actual} but the container declares ${json.integrity.payloadSHA256}. The file was corrupted or tampered with; nothing was loaded.`
    );
  }
  if (json.integrity.referenceLibraryLockedAt !== expected.referenceLibraryLockedAt) {
    throw new EplabValidationError(
      `Open refused: reference library snapshot mismatch — file was sealed against library ${json.integrity.referenceLibraryLockedAt} but this lab runs ${expected.referenceLibraryLockedAt}. Nothing was loaded.`
    );
  }

  const silicon = json.workspaces.find((/** @type {any} */ w) => w.id === 'silicon');
  const quantum = json.workspaces.find((/** @type {any} */ w) => w.id === 'quantum');
  const logicWs = json.workspaces.find((/** @type {any} */ w) => w.id === 'logic');
  const boardWs = json.workspaces.find((/** @type {any} */ w) => w.id === 'board');
  const defaultBoard = {
    viewMode: 'breadboard',
    supplyV: 5.0,
    components: [
      { id: 'r1', kind: 'resistor', label: 'R1', valueOhm: 1000, pinA: 'top+', pinB: 'E10', rotationDeg: 0 },
      { id: 'r2', kind: 'resistor', label: 'R2', valueOhm: 1000, pinA: 'C10', pinB: 'top-', rotationDeg: 90 },
      { id: 'led1', kind: 'led', label: 'LED1', forwardV: 1.8, seriesOhm: 120, color: '#22c55e', pinA: 'B10', pinB: 'F10', rotationDeg: 0 },
    ],
    jumpers: [{ id: 'j1', from: 'G10', to: 'top-', color: '#1e293b' }],
    selectedProbeNet: 'col_top_10',
    undoStack: [],
    redoStack: [],
  };
  const defaultLogic = {
    family: 'q4',
    customRadix: 5,
    gates: [{ id: 'gate_0', kind: 'AND', label: 'AND_0', radix: 4, position: [0, 0] }],
    wires: [
      { from: 'IN_A', to: 'gate_0', port: 'a', fromRadix: 4, toRadix: 4 },
      { from: 'IN_B', to: 'gate_0', port: 'b', fromRadix: 4, toRadix: 4 },
      { from: 'gate_0', to: 'OUT_Y', port: 'y', fromRadix: 4, toRadix: 4 },
    ],
    inputs: { a: 2, b: 1 },
    customIcs: [],
    instantiatedIcs: [],
    selectedIcId: null,
    alu: { family: 'q4', opcode: 'ADD', operandA: 2, operandB: 3 },
    lastRefusal: null,
    undoStack: [],
    redoStack: [],
  };
  const probes = silicon.probes.map((/** @type {string} */ entry, /** @type {number} */ i) => {
    const sep = entry.lastIndexOf('|');
    if (sep <= 0) throw new EplabValidationError(`Open refused: probe entry ${i} "${entry}" must be "<targetId>|<color>"`);
    return { id: (Date.now() % 100000) + i, targetId: entry.slice(0, sep), color: entry.slice(sep + 1), samples: [] };
  });
  const circuit = quantum.quantumCircuit || { pulses: { amplitude: 25, sigmaNs: 7.5, beta: 0 }, modality: 'fridge' };

  const socWs = json.workspaces.find((/** @type {any} */ w) => w.id === 'soc');
  const libWs = json.workspaces.find((/** @type {any} */ w) => w.id === 'library');
  /** @type {Record<string, unknown>} */
  const restoredStudioConfigs = {};
  if (quantum && quantum.studioConfig) restoredStudioConfigs.quantum = quantum.studioConfig;
  if (silicon && silicon.studioConfig) restoredStudioConfigs.tapeout = silicon.studioConfig;
  if (socWs && socWs.studioConfig) restoredStudioConfigs.chip = socWs.studioConfig;
  if (boardWs && boardWs.studioConfig) {
    if (boardWs.studioConfig.arduino) restoredStudioConfigs.arduino = boardWs.studioConfig.arduino;
    if (boardWs.studioConfig.mixedSignal) restoredStudioConfigs.mixedSignal = boardWs.studioConfig.mixedSignal;
  }
  if (libWs && libWs.studioConfig) restoredStudioConfigs.coInventor = libWs.studioConfig;

  const restoredScratchpad = {
    silicon: { components: silicon.components, wires: silicon.wires },
    quantum: { components: quantum ? quantum.components : [], wires: quantum ? quantum.wires : [] },
    logic: { components: logicWs ? logicWs.components : [], wires: logicWs ? logicWs.wires : [] },
    soc: { components: socWs ? socWs.components : [], wires: socWs ? socWs.wires : [] },
    board: { components: boardWs ? boardWs.components : [], wires: boardWs ? boardWs.wires : [] },
  };
  const hasMultiWsScratchpad = [
    restoredScratchpad.quantum,
    restoredScratchpad.logic,
    restoredScratchpad.soc,
    restoredScratchpad.board,
  ].some((entry) => entry.components.length > 0 || entry.wires.length > 0);

  const state = {
    sandboxComponents: silicon.components,
    ...(hasMultiWsScratchpad ? { scratchpad: restoredScratchpad } : {}),
    probes,
    workspace: json.session.workspace,
    vddSlider: json.session.vddSlider,
    drivePowerMW: json.session.drivePowerMW,
    npuAttached: json.session.npuAttached,
    peelDepth: json.session.peelDepth,
    sandboxOpen: json.session.sandboxOpen,
    activeBay: json.session.activeBay,
    bay1Mode: json.session.bay1Mode,
    pulseParams: { ...circuit.pulses },
    logic: logicWs && logicWs.logicCircuit ? { ...defaultLogic, ...logicWs.logicCircuit, lastRefusal: null, undoStack: [], redoStack: [] } : defaultLogic,
    board: boardWs && boardWs.boardCircuit ? { ...defaultBoard, ...boardWs.boardCircuit, undoStack: [], redoStack: [] } : defaultBoard,
    ...(Object.keys(restoredStudioConfigs).length > 0 ? { studioConfigs: restoredStudioConfigs } : {}),
  };
  return { state, wires: silicon.wires, name: json.name, payloadSHA256: json.integrity.payloadSHA256 };
}

// ---------------------------------------------------------------------------
// Persistence transports — DOM-guarded, honest degradation (web ↔ desktop).
// ---------------------------------------------------------------------------

/**
 * Web transport: download the `.eplab` bytes as a file (browser + WebView2).
 * @param {{ bytes: string }} sealed result of `buildEplabProject`
 * @param {string} filename
 * @returns {{ ok: boolean, mode: string, filename: string, reason: string | null }}
 */
export function downloadProjectFile(sealed, filename) {
  if (typeof document === 'undefined') {
    return { ok: false, mode: 'browser-download', filename, reason: 'no DOM surface in this runtime' };
  }
  const blob = new Blob([sealed.bytes], { type: 'application/json' });
  const url = URL.createObjectURL(blob);
  const a = document.createElement('a');
  a.href = url;
  a.download = filename;
  document.body.appendChild(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 1500);
  return { ok: true, mode: 'browser-download', filename, reason: null };
}

/**
 * Web transport: pick + read a `.eplab` file through a hidden file input.
 * Resolves `{ name, text }`, or `null` when cancelled / no DOM surface.
 * @returns {Promise<{ name: string, text: string } | null>}
 */
export function readProjectFileViaInput() {
  return new Promise((resolve) => {
    if (typeof document === 'undefined') {
      resolve(null);
      return;
    }
    const input = document.createElement('input');
    input.type = 'file';
    input.accept = '.eplab,application/json';
    input.style.display = 'none';
    let settled = false;
    const finish = (/** @type {{ name: string, text: string } | null} */ value) => {
      if (settled) return;
      settled = true;
      input.remove();
      resolve(value);
    };
    input.addEventListener('cancel', () => finish(null));
    input.addEventListener('change', () => {
      const file = input.files && input.files[0];
      if (!file) {
        finish(null);
        return;
      }
      if (typeof file.text === 'function') {
        file.text()
          .then((text) => finish({ name: file.name, text: String(text) }))
          .catch(() => finish(null));
        return;
      }
      const reader = new FileReader();
      reader.onload = () => finish({ name: file.name, text: String(reader.result) });
      reader.onerror = () => finish(null);
      reader.readAsText(file);
    });
    document.body.appendChild(input);
    input.click();
  });
}

/** Desktop transport result — mirrors the honest WP-1.1 degradation style. */
/**
 * Desktop transport: pick a save path via the native dialog, then write the
 * bytes through the feature-detected `__TAURI__.fs` surface. When the shell
 * does not expose an fs surface the caller falls back to the web transport
 * with the returned reason surfaced honestly.
 *
 * @param {{ bytes: string }} sealed result of `buildEplabProject`
 * @param {{
 *   openNativeFileDialog?: (opts?: any) => Promise<{ available: boolean, accepted: boolean, path: string | null, cancelled: boolean, reason: string | null }>,
 *   writeProjectFile?: (path: string, contents: string) => Promise<{ ok: boolean, path?: string | null, reason?: string | null }>,
 *   readProjectFile?: (path: string) => Promise<{ ok: boolean, name?: string, text: string, reason?: string | null }>,
 * }} desktop the WP-1.1 bridge (duck-typed)
 * @param {string} suggestedName
 * @returns {Promise<{ ok: boolean, mode: string, path: string | null, reason: string | null }>}
 */
export async function saveProjectViaDesktop(sealed, desktop, suggestedName) {
  if (!desktop || typeof desktop.openNativeFileDialog !== 'function') {
    return { ok: false, mode: 'desktop', path: null, reason: 'desktop bridge unavailable' };
  }
  const dialog = await desktop.openNativeFileDialog({
    kind: 'save-file',
    title: 'Save Electrophysics Lab Project',
    defaultFileName: suggestedName,
    filters: [{ name: 'Electrophysics Lab Project', extensions: ['eplab'] }],
  });
  if (!dialog.available || !dialog.accepted || !dialog.path) {
    return { ok: false, mode: 'desktop', path: null, reason: dialog.cancelled ? 'cancelled' : (dialog.reason || 'native dialog unavailable') };
  }
  if (typeof desktop.writeProjectFile === 'function') {
    const res = await desktop.writeProjectFile(dialog.path, sealed.bytes);
    if (res.ok) return { ok: true, mode: 'desktop', path: res.path || dialog.path, reason: null };
    return { ok: false, mode: 'desktop', path: dialog.path, reason: res.reason || 'native project write failed' };
  }
  const tauri = /** @type {{ __TAURI__?: { fs?: { writeTextFile?: (path: string, data: string) => Promise<unknown> } } }} */ (globalThis).__TAURI__;
  if (!tauri || !tauri.fs || typeof tauri.fs.writeTextFile !== 'function') {
    return { ok: false, mode: 'desktop', path: dialog.path, reason: 'native dialog accepted, but this shell does not expose an fs write surface yet — falling back to browser persistence' };
  }
  try {
    await tauri.fs.writeTextFile(dialog.path, sealed.bytes);
    return { ok: true, mode: 'desktop', path: dialog.path, reason: null };
  } catch (err) {
    return { ok: false, mode: 'desktop', path: dialog.path, reason: err instanceof Error ? err.message : String(err) };
  }
}

/**
 * Desktop transport: pick + read a project through the native dialog and the
 * feature-detected `__TAURI__.fs` read surface.
 *
 * @param {{
 *   openNativeFileDialog?: (opts?: any) => Promise<{ available: boolean, accepted: boolean, path: string | null, cancelled: boolean, reason: string | null }>,
 *   writeProjectFile?: (path: string, contents: string) => Promise<{ ok: boolean, path?: string | null, reason?: string | null }>,
 *   readProjectFile?: (path: string) => Promise<{ ok: boolean, name?: string, text: string, reason?: string | null }>,
 * }} desktop the WP-1.1 bridge (duck-typed)
 * @returns {Promise<{ ok: boolean, name: string, text: string, reason: string | null }>}
 */
export async function openProjectViaDesktop(desktop) {
  if (!desktop || typeof desktop.openNativeFileDialog !== 'function') {
    return { ok: false, name: '', text: '', reason: 'desktop bridge unavailable' };
  }
  const dialog = await desktop.openNativeFileDialog({
    kind: 'open-file',
    title: 'Open Electrophysics Lab Project',
    filters: [{ name: 'Electrophysics Lab Project', extensions: ['eplab'] }],
  });
  if (!dialog.available || !dialog.accepted || !dialog.path) {
    return { ok: false, name: '', text: '', reason: dialog.cancelled ? 'cancelled' : (dialog.reason || 'native dialog unavailable') };
  }
  if (typeof desktop.readProjectFile === 'function') {
    const res = await desktop.readProjectFile(dialog.path);
    if (res.ok) return { ok: true, name: res.name || 'project.eplab', text: res.text, reason: null };
    return { ok: false, name: '', text: '', reason: res.reason || 'native project read failed' };
  }
  const tauri = /** @type {{ __TAURI__?: { fs?: { readTextFile?: (path: string) => Promise<string> } } }} */ (globalThis).__TAURI__;
  if (!tauri || !tauri.fs || typeof tauri.fs.readTextFile !== 'function') {
    return { ok: false, name: '', text: '', reason: 'native dialog accepted, but this shell does not expose an fs read surface yet — falling back to the browser file picker' };
  }
  try {
    const text = await tauri.fs.readTextFile(dialog.path);
    const name = String(dialog.path).replace(/\\/g, '/').split('/').pop() || 'project.eplab';
    return { ok: true, name, text, reason: null };
  } catch (err) {
    return { ok: false, name: '', text: '', reason: err instanceof Error ? err.message : String(err) };
  }
}

// ---------------------------------------------------------------------------
// Auto-save — 30 s interval + window blur, committed state only, sealed on
// every batch like an explicit save.
// ---------------------------------------------------------------------------

/**
 * Store the sealed project as the auto-save slot. @param {Record<string, unknown>} project
 * @returns {boolean} whether the runtime had a localStorage surface
 */
export function saveAutosave(project) {
  if (typeof localStorage === 'undefined') return false;
  try {
    localStorage.setItem(AUTOSAVE_KEY, canonicalJson(project));
    return true;
  } catch {
    return false;
  }
}

/** Raw auto-save bytes, or null when absent / no localStorage surface. @returns {string | null} */
export function loadAutosaveRaw() {
  if (typeof localStorage === 'undefined') return null;
  try {
    return localStorage.getItem(AUTOSAVE_KEY);
  } catch {
    return null;
  }
}

/** Drop the auto-save slot (used after a refused restore — fail-closed hygiene). @returns {boolean} */
export function clearAutosave() {
  if (typeof localStorage === 'undefined') return false;
  try {
    localStorage.removeItem(AUTOSAVE_KEY);
    return true;
  } catch {
    return false;
  }
}

/**
 * Validate + map the auto-save slot to a committed-state patch.
 * Throws `EplabValidationError` on any mismatch (caller clears the slot and
 * shows the reason — never a partial restore).
 *
 * @param {{ referenceLibraryLockedAt: string }} expected current MANIFEST generatedAt
 * @returns {Promise<{ state: Record<string, unknown>, wires: Array<{ from: string, to: string }>, name: string, payloadSHA256: string } | null>} null when no auto-save exists
 */
export async function restoreAutosave(expected) {
  const raw = loadAutosaveRaw();
  if (raw === null) return null;
  let json;
  try {
    json = JSON.parse(raw);
  } catch (err) {
    throw new EplabValidationError(`Auto-save restore refused: stored bytes are not valid JSON (${err instanceof Error ? err.message : String(err)})`);
  }
  return validateEplabProject(json, expected);
}

/**
 * Default project filename — `experiment-<UTC stamp>.eplab`. @returns {string}
 */
export function defaultProjectName() {
  const d = new Date();
  const p = (/** @type {number} */ n) => String(n).padStart(2, '0');
  return `experiment-${d.getUTCFullYear()}${p(d.getUTCMonth() + 1)}${p(d.getUTCDate())}-${p(d.getUTCHours())}${p(d.getUTCMinutes())}${p(d.getUTCSeconds())}.eplab`;
}
// ===========================================================================
// TODO V3-014 — Deterministic .eplab Project Archive (Per-Artifact SHA-256
// Manifest) & Structural Diff Engine across Components, Nets, Parameters,
// Layout Deltas, and PhysicsBuildSuccessReport Margin Shifts
// ===========================================================================

export const EPLAB_ARCHIVE_FORMAT = 'invention-lab/eplab-archive/2';
export const EPLAB_ARCHIVE_ARTIFACT_KEYS = Object.freeze([
  'equations.json',
  'layouts.json',
  'physics_build_success.json',
  'schematics.json',
  'simulation_receipts.json',
  'solver_options.json',
]);

const SHA256_RE = /^[a-f0-9]{64}$/;

/**
 * Build a deterministic, recursively key-sorted `.eplab` archive with per-artifact
 * SHA-256 digests and a top-level manifest seal.
 *
 * @param {{
 *   name?: string,
 *   studio: string,
 *   schematics?: Record<string, any>,
 *   layouts?: Record<string, any>,
 *   equations?: Record<string, any>,
 *   solverOptions?: Record<string, any>,
 *   prngSeed?: number,
 *   physicsBuildSuccess?: Record<string, any> | null,
 *   simulationReceipts?: Array<Record<string, any>>,
 *   referenceLibraryLockedAt?: string,
 *   createdAt?: string,
 * }} input
 */
export async function buildDeterministicEplabArchive(input) {
  if (!input || typeof input !== 'object') {
    throw new EplabValidationError('Archive input must be a non-null object');
  }
  const studio = String(input.studio || '').trim();
  if (!['silicon', 'logic', 'soc', 'board', 'quantum'].includes(studio)) {
    throw new EplabValidationError(`Unsupported archive studio '${studio}'`);
  }
  const prngSeed = typeof input.prngSeed === 'number' && Number.isFinite(input.prngSeed)
    ? Math.trunc(input.prngSeed)
    : 2026;

  /** @type {Record<string, any>} */
  const artifacts = {
    'equations.json': input.equations && typeof input.equations === 'object' ? input.equations : {},
    'layouts.json': input.layouts && typeof input.layouts === 'object' ? input.layouts : { footprints: [], segments: [], polygons: [] },
    'physics_build_success.json': input.physicsBuildSuccess ?? null,
    'schematics.json': input.schematics && typeof input.schematics === 'object' ? input.schematics : { components: [], nets: [], wires: [] },
    'simulation_receipts.json': Array.isArray(input.simulationReceipts) ? input.simulationReceipts : [],
    'solver_options.json': input.solverOptions && typeof input.solverOptions === 'object' ? input.solverOptions : {},
  };

  /** @type {Record<string, { sha256: string, byteLength: number }>} */
  const manifestArtifacts = {};
  const enc = new TextEncoder();
  for (const key of EPLAB_ARCHIVE_ARTIFACT_KEYS) {
    const canon = canonicalJson(artifacts[key]);
    manifestArtifacts[key] = {
      sha256: await sha256Hex(canon),
      byteLength: enc.encode(canon).byteLength,
    };
  }

  const header = {
    createdAt: typeof input.createdAt === 'string' && input.createdAt ? input.createdAt : '2026-01-01T00:00:00.000Z',
    format: EPLAB_ARCHIVE_FORMAT,
    formatVersion: 2,
    name: typeof input.name === 'string' && input.name.trim() ? input.name.trim() : `${studio}-project.eplab`,
    prngSeed,
    referenceLibraryLockedAt: typeof input.referenceLibraryLockedAt === 'string' ? input.referenceLibraryLockedAt : '',
    studio,
  };

  const manifestSealInput = {
    ...header,
    artifacts: manifestArtifacts,
  };
  const archiveSha256 = await sha256Hex(canonicalJson(manifestSealInput));

  const archive = {
    ...header,
    artifacts,
    manifest: {
      algorithm: 'SHA-256',
      archiveSha256,
      artifacts: manifestArtifacts,
    },
  };

  const jsonText = canonicalJson(archive);
  return { archive, jsonText, archiveSha256 };
}

/**
 * Fail-closed verification & import of a deterministic `.eplab` archive.
 * Any single-byte tamper in any artifact, manifest entry, or canonical encoding
 * throws `EplabValidationError` with exact expected vs. actual SHA-256 diagnostics.
 *
 * @param {string | Uint8Array} rawInput
 * @param {{ expectedReferenceLibraryLockedAt?: string }} [opts]
 */
export async function verifyAndImportEplabArchive(rawInput, opts = {}) {
  let text;
  if (rawInput instanceof Uint8Array) {
    try {
      text = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true }).decode(rawInput);
    } catch (err) {
      throw new EplabValidationError(`Archive UTF-8 decode failed: ${err instanceof Error ? err.message : String(err)}`);
    }
  } else if (typeof rawInput === 'string') {
    text = rawInput;
  } else {
    throw new EplabValidationError('Archive input must be a UTF-8 string or Uint8Array');
  }

  /** @type {any} */
  let parsed;
  try {
    parsed = JSON.parse(text);
  } catch (err) {
    throw new EplabValidationError(`Archive JSON parse failed: ${err instanceof Error ? err.message : String(err)}`);
  }

  if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) {
    throw new EplabValidationError('Archive root must be a JSON object');
  }
  if (parsed.format !== EPLAB_ARCHIVE_FORMAT || parsed.formatVersion !== 2) {
    throw new EplabValidationError(`Unsupported archive format '${String(parsed.format)}' (expected '${EPLAB_ARCHIVE_FORMAT}')`);
  }
  if (!parsed.artifacts || typeof parsed.artifacts !== 'object' || !parsed.manifest || typeof parsed.manifest !== 'object') {
    throw new EplabValidationError('Archive missing required artifacts or manifest object');
  }
  if (parsed.manifest.algorithm !== 'SHA-256') {
    throw new EplabValidationError(`Unsupported manifest hash algorithm '${String(parsed.manifest.algorithm)}'`);
  }

  const artKeys = Object.keys(parsed.artifacts).sort();
  const manKeys = Object.keys(parsed.manifest.artifacts || {}).sort();
  const expectedKeys = [...EPLAB_ARCHIVE_ARTIFACT_KEYS].sort();
  if (JSON.stringify(artKeys) !== JSON.stringify(expectedKeys) || JSON.stringify(manKeys) !== JSON.stringify(expectedKeys)) {
    throw new EplabValidationError(
      `Archive manifest key set mismatch: artifacts=[${artKeys.join(',')}], manifest=[${manKeys.join(',')}]`
    );
  }

  const enc = new TextEncoder();
  /** @type {Record<string, string>} */
  const artifactDigests = {};
  for (const key of expectedKeys) {
    const entry = parsed.manifest.artifacts[key];
    if (!entry || typeof entry.sha256 !== 'string' || !SHA256_RE.test(entry.sha256)) {
      throw new EplabValidationError(`Manifest entry '${key}' has invalid SHA-256 format`);
    }
    const canon = canonicalJson(parsed.artifacts[key]);
    const actualSha = await sha256Hex(canon);
    const actualBytes = enc.encode(canon).byteLength;
    if (actualSha !== entry.sha256) {
      throw new EplabValidationError(
        `SHA-256 mismatch on artifact '${key}': expected ${entry.sha256}, actual ${actualSha}`
      );
    }
    if (typeof entry.byteLength !== 'number' || actualBytes !== entry.byteLength) {
      throw new EplabValidationError(
        `Byte length mismatch on artifact '${key}': expected ${String(entry.byteLength)}, actual ${actualBytes}`
      );
    }
    artifactDigests[key] = actualSha;
  }

  const declaredArchiveSha = parsed.manifest.archiveSha256;
  if (typeof declaredArchiveSha !== 'string' || !SHA256_RE.test(declaredArchiveSha)) {
    throw new EplabValidationError('Manifest archiveSha256 is missing or malformed');
  }

  const sealInput = {
    artifacts: parsed.manifest.artifacts,
    createdAt: parsed.createdAt,
    format: parsed.format,
    formatVersion: parsed.formatVersion,
    name: parsed.name,
    prngSeed: parsed.prngSeed,
    referenceLibraryLockedAt: parsed.referenceLibraryLockedAt,
    studio: parsed.studio,
  };
  const actualArchiveSha = await sha256Hex(canonicalJson(sealInput));
  if (actualArchiveSha !== declaredArchiveSha) {
    throw new EplabValidationError(
      `SHA-256 mismatch on archive manifest: expected ${declaredArchiveSha}, actual ${actualArchiveSha}`
    );
  }

  const canonicalRaw = canonicalJson(parsed);
  if (canonicalRaw !== text) {
    const expectedRawSha = await sha256Hex(canonicalRaw);
    const actualRawSha = await sha256Hex(text);
    throw new EplabValidationError(
      `SHA-256 mismatch on canonical archive bytes: expected ${expectedRawSha}, actual ${actualRawSha}`
    );
  }

  if (
    opts.expectedReferenceLibraryLockedAt &&
    parsed.referenceLibraryLockedAt !== opts.expectedReferenceLibraryLockedAt
  ) {
    throw new EplabValidationError(
      `Reference library snapshot mismatch: archive='${String(parsed.referenceLibraryLockedAt)}' vs expected='${opts.expectedReferenceLibraryLockedAt}'`
    );
  }

  return {
    archive: parsed,
    archiveSha256: actualArchiveSha,
    artifactDigests,
  };
}

/**
 * Flatten nested plain objects into dot-keyed entries for exact parameter diffing.
 * @param {any} obj
 * @param {string} [prefix]
 * @param {Map<string, any>} [out]
 */
function flattenParams(obj, prefix = '', out = new Map()) {
  if (obj === null || typeof obj !== 'object' || Array.isArray(obj)) {
    if (prefix) out.set(prefix, obj);
    return out;
  }
  for (const k of Object.keys(obj).sort()) {
    const p = prefix ? `${prefix}.${k}` : k;
    const v = obj[k];
    if (v !== null && typeof v === 'object' && !Array.isArray(v)) {
      flattenParams(v, p, out);
    } else {
      out.set(p, v);
    }
  }
  return out;
}

/**
 * Diff two keyed arrays by canonical identifier field.
 * @param {any[]} arrA
 * @param {any[]} arrB
 * @param {(item: any, idx: number) => string} keyFn
 */
function diffKeyedList(arrA, arrB, keyFn) {
  const mapA = new Map();
  const mapB = new Map();
  (Array.isArray(arrA) ? arrA : []).forEach((item, i) => mapA.set(keyFn(item, i), item));
  (Array.isArray(arrB) ? arrB : []).forEach((item, i) => mapB.set(keyFn(item, i), item));

  /** @type {string[]} */
  const added = [];
  /** @type {string[]} */
  const removed = [];
  /** @type {Array<{ id: string, before: any, after: any }>} */
  const modified = [];

  for (const [k, vB] of mapB.entries()) {
    if (!mapA.has(k)) {
      added.push(k);
    } else {
      const vA = mapA.get(k);
      if (canonicalJson(vA) !== canonicalJson(vB)) {
        modified.push({ id: k, before: vA, after: vB });
      }
    }
  }
  for (const k of mapA.keys()) {
    if (!mapB.has(k)) removed.push(k);
  }
  added.sort();
  removed.sort();
  modified.sort((x, y) => x.id.localeCompare(y.id));
  return { added, removed, modified };
}

/**
 * Structural diff engine comparing two `.eplab` archives across components, nets,
 * parameters, layout deltas, and `PhysicsBuildSuccessReport` margin shifts.
 *
 * @param {any} archiveAInput
 * @param {any} archiveBInput
 */
export function diffEplabArchives(archiveAInput, archiveBInput) {
  const a = archiveAInput?.archive ?? archiveAInput;
  const b = archiveBInput?.archive ?? archiveBInput;
  if (!a?.artifacts || !b?.artifacts) {
    throw new EplabValidationError('diffEplabArchives requires two valid .eplab archive objects');
  }

  const schA = a.artifacts['schematics.json'] || {};
  const schB = b.artifacts['schematics.json'] || {};
  const components = diffKeyedList(
    schA.components || [],
    schB.components || [],
    (c, i) => String(c?.id || c?.refdes || `comp_${i}`)
  );

  const netsListA = Array.isArray(schA.nets) && schA.nets.length > 0
    ? schA.nets
    : (Array.isArray(schA.wires) ? schA.wires : []);
  const netsListB = Array.isArray(schB.nets) && schB.nets.length > 0
    ? schB.nets
    : (Array.isArray(schB.wires) ? schB.wires : []);
  const nets = diffKeyedList(
    netsListA,
    netsListB,
    (n, i) => typeof n === 'string' ? n : String(n?.name || n?.id || (n?.from && n?.to ? `${n.from}->${n.to}` : `net_${i}`))
  );

  const paramMapA = flattenParams({
    prngSeed: a.prngSeed,
    solverOptions: a.artifacts['solver_options.json'] || {},
    equations: a.artifacts['equations.json'] || {},
  });
  const paramMapB = flattenParams({
    prngSeed: b.prngSeed,
    solverOptions: b.artifacts['solver_options.json'] || {},
    equations: b.artifacts['equations.json'] || {},
  });
  /** @type {string[]} */
  const paramsAdded = [];
  /** @type {string[]} */
  const paramsRemoved = [];
  /** @type {Array<{ path: string, before: any, after: any }>} */
  const paramsModified = [];
  for (const [k, vB] of paramMapB.entries()) {
    if (!paramMapA.has(k)) paramsAdded.push(k);
    else if (canonicalJson(paramMapA.get(k)) !== canonicalJson(vB)) {
      paramsModified.push({ path: k, before: paramMapA.get(k), after: vB });
    }
  }
  for (const k of paramMapA.keys()) {
    if (!paramMapB.has(k)) paramsRemoved.push(k);
  }
  const parameters = { added: paramsAdded, removed: paramsRemoved, modified: paramsModified };

  const layA = a.artifacts['layouts.json'] || {};
  const layB = b.artifacts['layouts.json'] || {};
  const layoutItemsA = [
    ...(Array.isArray(layA.footprints) ? layA.footprints.map((/** @type {any} */ f, /** @type {number} */ i) => ({ _key: `fp:${f?.refdes || f?.id || i}`, ...f })) : []),
    ...(Array.isArray(layA.segments) ? layA.segments.map((/** @type {any} */ s, /** @type {number} */ i) => ({ _key: `seg:${s?.id || i}`, ...s })) : []),
    ...(Array.isArray(layA.polygons) ? layA.polygons.map((/** @type {any} */ p, /** @type {number} */ i) => ({ _key: `poly:${p?.id || i}`, ...p })) : []),
  ];
  const layoutItemsB = [
    ...(Array.isArray(layB.footprints) ? layB.footprints.map((/** @type {any} */ f, /** @type {number} */ i) => ({ _key: `fp:${f?.refdes || f?.id || i}`, ...f })) : []),
    ...(Array.isArray(layB.segments) ? layB.segments.map((/** @type {any} */ s, /** @type {number} */ i) => ({ _key: `seg:${s?.id || i}`, ...s })) : []),
    ...(Array.isArray(layB.polygons) ? layB.polygons.map((/** @type {any} */ p, /** @type {number} */ i) => ({ _key: `poly:${p?.id || i}`, ...p })) : []),
  ];
  const layoutDeltas = diffKeyedList(layoutItemsA, layoutItemsB, (item) => item._key);

  const pbsA = a.artifacts['physics_build_success.json'] || null;
  const pbsB = b.artifacts['physics_build_success.json'] || null;
  const beforePct = typeof pbsA?.predictedBuildSuccessPct === 'number' ? pbsA.predictedBuildSuccessPct : null;
  const afterPct = typeof pbsB?.predictedBuildSuccessPct === 'number' ? pbsB.predictedBuildSuccessPct : null;
  const deltaPct = beforePct !== null && afterPct !== null ? Number((afterPct - beforePct).toFixed(4)) : null;

  const buildSuccessShift = {
    beforePct,
    afterPct,
    deltaPct,
    beforeWilsonLowPct: typeof pbsA?.wilson95LowerPct === 'number' ? pbsA.wilson95LowerPct : null,
    afterWilsonLowPct: typeof pbsB?.wilson95LowerPct === 'number' ? pbsB.wilson95LowerPct : null,
    beforeWilsonHighPct: typeof pbsA?.wilson95UpperPct === 'number' ? pbsA.wilson95UpperPct : null,
    afterWilsonHighPct: typeof pbsB?.wilson95UpperPct === 'number' ? pbsB.wilson95UpperPct : null,
    beforeTier: pbsA?.validationTier ?? null,
    afterTier: pbsB?.validationTier ?? null,
  };

  const totalChanges =
    components.added.length + components.removed.length + components.modified.length +
    nets.added.length + nets.removed.length + nets.modified.length +
    parameters.added.length + parameters.removed.length + parameters.modified.length +
    layoutDeltas.added.length + layoutDeltas.removed.length + layoutDeltas.modified.length +
    (deltaPct !== null && Math.abs(deltaPct) > 1e-9 ? 1 : 0);

  return {
    components,
    nets,
    parameters,
    layoutDeltas,
    buildSuccessShift,
    summary: {
      totalChanges,
      identical: totalChanges === 0 && a.manifest?.archiveSha256 === b.manifest?.archiveSha256,
      studioA: String(a.studio || ''),
      studioB: String(b.studio || ''),
      archiveSha256A: String(a.manifest?.archiveSha256 || ''),
      archiveSha256B: String(b.manifest?.archiveSha256 || ''),
    },
  };
}