/**
 * WP-1.6 — frontend admission-refusal surface (the UI half of the §2.3
 * fail-closed admission contract).
 *
 * The kernel-side admission controller lives in `ep-core` (WP-1.2, Rust,
 * 16 unit tests). This module is its UI reflection: the typed refusal
 * payload `{ admitted: false, reason }` that `AdmissionBanner.tsx` renders
 * in the dock and the status bar, plus the runtime detection of workloads
 * that exceed the §2.3 interactive budgets at the frame boundary.
 *
 * Budgets are the documented interactive budgets of
 * `docs/master-plan/02_SYSTEM_ARCHITECTURE.md` §2.3 — the same constants
 * `ep-core` enforces and the desktop shell mirrors (WP-1.1). Refusal
 * reasons carry the requested value, the exact limit and the citation, and
 * are passed through **verbatim** to the UI — never clamped, summarized
 * away, or hidden (Builder Rule 1 / Law 4).
 *
 * Plain ESM (no imports) so the Node unit tests (tests/wp16-admission
 * -dock.test.mjs) and the browser bundle share the exact same
 * implementation — same pattern as src/engine/solverFrame.mjs.
 */

export const ADMISSION_SOURCE =
  'docs/master-plan/02_SYSTEM_ARCHITECTURE.md §2.3 (interactive budgets)';

/** Documented §2.3 interactive budgets (identical to ep-core's constants). */
export const ADMISSION_BUDGETS = Object.freeze({
  quantumMaxQubits: 6, // interactive density matrix: n ≤ 6 (d ≤ 64), 60 Hz
  mnaMaxNodes: 64, // MNA netlist per frame
  mnaMaxVoltageSources: 32, // MNA voltage sources per frame
  thermalMaxCols: 128, // thermal grid per workspace
  thermalMaxRows: 128,
  arenaMaxBytes: 536870912, // 512 MiB kernel arena (app ≤ 2 GB, Law 4)
});

/** The four budget domains of §2.3 (one refusal class each). */
export const ADMISSION_DOMAINS = Object.freeze(['quantum', 'mna', 'thermal', 'arena']);

/** Tiered execution profiles mirroring ep-core::admission::ExecutionProfile (TODO V3-002). */
export const EXECUTION_PROFILES = Object.freeze([
  'browser_interactive',
  'native_desktop',
  'native_signoff',
]);

export const PROFILE_BUDGETS = Object.freeze({
  browser_interactive: ADMISSION_BUDGETS,
  native_desktop: Object.freeze({
    quantumMaxQubits: 12,
    quantumStatevectorMaxQubits: 26,
    mnaMaxNodes: 100_000,
    mnaMaxVoltageSources: 16_384,
    thermalMaxCols: 2_048,
    thermalMaxRows: 2_048,
    arenaMaxBytes: 8 * 1024 * 1024 * 1024,
  }),
  native_signoff: Object.freeze({
    quantumMaxQubits: 16,
    quantumStatevectorMaxQubits: 32,
    mnaMaxNodes: 10_000_000,
    mnaMaxVoltageSources: 1_000_000,
    thermalMaxCols: 16_384,
    thermalMaxRows: 16_384,
    arenaMaxBytes: 64 * 1024 * 1024 * 1024,
  }),
});

export function getBudgetsForProfile(profile = 'browser_interactive') {
  if (typeof profile !== 'string' || !Object.prototype.hasOwnProperty.call(PROFILE_BUDGETS, profile)) {
    throw new RangeError(`Unknown execution profile: ${String(profile)}`);
  }
  return PROFILE_BUDGETS[profile];
}

const REFUSAL_RING_LEN = 8;
const refusalRing = new Array(REFUSAL_RING_LEN);
for (let i = 0; i < REFUSAL_RING_LEN; i++) {
  refusalRing[i] = { admitted: false, reason: '', domain: '', requested: 0, limit: 0, tsUnixMs: 0 };
}
let refusalCursor = 0;
let refusalCount = 0;
let latestRefusal = null; // stable reference between publishes (React snapshot)
const refusalListeners = new Set();
let notifyScheduled = false;

/**
 * Evaluate one workload against the §2.3 budgets.
 *
 * Request shapes (domain → measures):
 * - `quantum`: `{ domain:'quantum', qubits }`
 * - `mna`: `{ domain:'mna', nodes, voltageSources? }`
 * - `thermal`: `{ domain:'thermal', cols, rows }`
 * - `arena`: `{ domain:'arena', bytes }`
 *
 * Returns `{ admitted: true, request }` or an honest refusal
 * `{ admitted: false, reason, domain, requested, limit }`. Non-finite or
 * negative measures are refused too (fail-closed — no silent clamps).
 */
export function admitWorkload(request) {
  return admitWorkloadForProfile(request, 'browser_interactive');
}

export function admitWorkloadForProfile(request, profile = 'browser_interactive') {
  const budgets = getBudgetsForProfile(profile);
  const src = profile === 'browser_interactive' ? ADMISSION_SOURCE : `execution profile '${profile}' (TODO V3-002)`;
  if (!request || typeof request !== 'object') {
    return refuse('mna', NaN, budgets.mnaMaxNodes, 'malformed admission request');
  }
  const domain = request.domain;
  const num = (v) => (typeof v === 'number' && Number.isFinite(v) ? v : NaN);
  switch (domain) {
    case 'quantum': {
      const qubits = num(request.qubits);
      if (!(qubits >= 0)) return refuse('quantum', qubits, budgets.quantumMaxQubits, 'non-finite qubit count');
      if (qubits > budgets.quantumMaxQubits) {
        return refuse(
          'quantum',
          qubits,
          budgets.quantumMaxQubits,
          `admission refused: quantum workload requests ${qubits} qubits, interactive budget is ≤ ${budgets.quantumMaxQubits} (density matrix d ≤ 64) — ${src}`
        );
      }
      return { admitted: true, request };
    }
    case 'mna': {
      const nodes = num(request.nodes);
      const vsrc = request.voltageSources === undefined ? 0 : num(request.voltageSources);
      if (!(nodes >= 0)) return refuse('mna', nodes, budgets.mnaMaxNodes, 'non-finite node count');
      if (nodes > budgets.mnaMaxNodes) {
        return refuse(
          'mna',
          nodes,
          budgets.mnaMaxNodes,
          `admission refused: MNA workload requests ${nodes} nodes, budget is ≤ ${budgets.mnaMaxNodes} per frame — ${src}`
        );
      }
      if (!(vsrc >= 0)) return refuse('mna', vsrc, budgets.mnaMaxVoltageSources, 'non-finite voltage-source count');
      if (vsrc > budgets.mnaMaxVoltageSources) {
        return refuse(
          'mna',
          vsrc,
          budgets.mnaMaxVoltageSources,
          `admission refused: MNA workload requests ${vsrc} voltage sources, budget is ≤ ${budgets.mnaMaxVoltageSources} per frame — ${src}`
        );
      }
      return { admitted: true, request };
    }
    case 'thermal': {
      const cols = num(request.cols);
      const rows = num(request.rows);
      const lim = `${budgets.thermalMaxCols}×${budgets.thermalMaxRows}`;
      if (!(cols >= 0) || !(rows >= 0)) return refuse('thermal', NaN, NaN, 'non-finite thermal grid measure');
      if (cols > budgets.thermalMaxCols || rows > budgets.thermalMaxRows) {
        return refuse(
          'thermal',
          Math.max(cols, rows),
          Math.max(budgets.thermalMaxCols, budgets.thermalMaxRows),
          `admission refused: thermal workload requests ${cols}×${rows} cells, budget is ≤ ${lim} per workspace — ${src}`
        );
      }
      return { admitted: true, request };
    }
    case 'arena': {
      const bytes = num(request.bytes);
      if (!(bytes >= 0)) return refuse('arena', bytes, budgets.arenaMaxBytes, 'non-finite byte count');
      if (bytes > budgets.arenaMaxBytes) {
        return refuse(
          'arena',
          bytes,
          budgets.arenaMaxBytes,
          `admission refused: kernel arena requests ${bytes} bytes, budget is ≤ ${budgets.arenaMaxBytes} (512 MiB, app ≤ 2 GB per Law 4) — ${src}`
        );
      }
      return { admitted: true, request };
    }
    default:
      return refuse(String(domain), NaN, NaN, 'unknown admission domain');
  }
}

function refuse(domain, requested, limit, reason) {
  return { admitted: false, reason, domain, requested, limit };
}

/**
 * Publish a refusal to the banner bus (bounded pre-allocated ring — the
 * oldest refusal is overwritten; nothing is dropped silently without the
 * `refusalCount` monotonic counter recording it). Allocation happens only
 * on the rare publish event, never per frame.
 */
export function publishRefusal(outcome) {
  if (!outcome || outcome.admitted !== false || typeof outcome.reason !== 'string') {
    throw new Error('publishRefusal requires an { admitted: false, reason } outcome');
  }
  const slot = refusalRing[refusalCursor];
  slot.admitted = false;
  slot.reason = outcome.reason;
  slot.domain = outcome.domain ?? '';
  slot.requested = Number.isFinite(outcome.requested) ? outcome.requested : -1;
  slot.limit = Number.isFinite(outcome.limit) ? outcome.limit : -1;
  slot.tsUnixMs = Date.now();
  refusalCursor = (refusalCursor + 1) % REFUSAL_RING_LEN;
  refusalCount += 1;
  latestRefusal = slot;
  if (!notifyScheduled) {
    notifyScheduled = true;
    // Coalesce same-tick publishes into one React notification.
    queueMicrotask(() => {
      notifyScheduled = false;
      for (const fn of refusalListeners) fn(latestRefusal);
    });
  }
  return slot;
}

/** Subscribe to refusal publishes. Returns the unsubscribe function. */
export function subscribeRefusals(fn) {
  refusalListeners.add(fn);
  return () => refusalListeners.delete(fn);
}

/** Latest refusal payload (stable object reference; React-safe snapshot). */
export function getLatestRefusal() {
  return latestRefusal;
}

/** Monotonic count of every refusal ever published this session. */
export function getRefusalCount() {
  return refusalCount;
}

/** Bounded ring of the last ≤ 8 refusals (oldest first, live slots). */
export function readRefusalRing() {
  const out = [];
  for (let i = 0; i < REFUSAL_RING_LEN; i++) {
    const slot = refusalRing[(refusalCursor + i) % REFUSAL_RING_LEN];
    if (slot.tsUnixMs > 0) out.push(slot);
  }
  return out;
}

/** Reset session state (unit-test isolation; never called per frame). */
export function resetAdmissionSurface() {
  for (const slot of refusalRing) slot.tsUnixMs = 0;
  refusalCursor = 0;
  refusalCount = 0;
  latestRefusal = null;
}

/**
 * Convenience: evaluate a workload and publish it when refused. Returns the
 * outcome either way — the caller never needs to remember to surface it.
 */
export function admitAndSurface(request) {
  const outcome = admitWorkload(request);
  if (outcome.admitted === false) publishRefusal(outcome);
  return outcome;
}

/** The API surface mounted on `window.__lab` for e2e determinism. */
export const admissionSurfaceApi = {
  budgets: ADMISSION_BUDGETS,
  source: ADMISSION_SOURCE,
  admitWorkload,
  admitAndSurface,
  publishRefusal,
  latest: getLatestRefusal,
  count: getRefusalCount,
  ring: readRefusalRing,
};
