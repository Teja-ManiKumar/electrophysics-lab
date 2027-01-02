import type { BreakthroughBundle } from '../physics/quantumClient.js';
import { createInitialDrilldownState, type MultiScaleDrilldownState } from '../bays/cad/multiScaleDrilldownModel.mjs';
// Minimal dependency-free external store (used with React useSyncExternalStore).
export type BayId = 0 | 1 | 2 | 3 | 4 | 5;
export type Bay1Mode = 'fridge' | 'mzi' | 'tweezer';

export interface PhysicsHud {
  vdd: number;
  voutQ4: number;
  voutBin: number;
  iRail: number;
  traceC: number;
  pcbC: number;
  junctionC: number;
  cryoK: number;
  driveW: number;
  melted: boolean;
  shorted: boolean;
  paused: boolean;
}

export interface ForensicState {
  report: {
    failure: { type: string; severity: string; value: number; threshold: number; node: string | null; governingEquation: string; note: string };
    peaks: Record<string, number | null>;
    oscilloscope: Array<Record<string, number | undefined>>;
    meta: Record<string, unknown>;
  };
  replay: Array<{ t: number; vdd: number; vgsMax: number; iMax: number; tempMaxC: number; nodes: Record<string, number>; temps: Record<string, number> }>;
  fix: { title: string; description: string; patch: Record<string, number | null>; source: string } | null;
}

export interface QuantumHud {
  bloch: Array<{ x: number; y: number; z: number; purity: number }>;
  gateFidelity: number | null;
}

export interface QuantumExperiment {
  running: boolean;
  k: number;
  total: number;
  history: Array<{ k: number; error: number }>;
  bundle: BreakthroughBundle | null;
  finalError: number | null;
}

export interface SandboxComponent {
  id: string;
  kind: string;
  params?: Record<string, unknown>;
  nodes: string[];
  pins?: Array<{
    name: string;
    domain: 'electrical' | 'logic' | 'thermal' | 'mechanical' | 'quantum_rf' | 'acausal';
    width: number;
    radix?: number;
    direction?: 'in' | 'out' | 'inout' | 'power';
    acausalDomain?: string;
  }>;
  position: [number, number];
  rotationDeg?: number;
  mirroredX?: boolean;
  backingSource?: string | null;
  macroId?: string;
  paramOverrides?: Record<string, unknown>;
  label?: string;
}

export type ScratchpadWorkspaceId = 'silicon' | 'logic' | 'soc' | 'board' | 'quantum';

export interface WorkspaceScratchpadState {
  components: SandboxComponent[];
  wires: Array<{
    from: string;
    to: string;
    fromPin?: string;
    toPin?: string;
    domain?: 'electrical' | 'logic' | 'thermal' | 'mechanical' | 'quantum_rf' | 'acausal';
    width?: number;
    busName?: string;
    waypoints?: Array<[number, number]>;
  }>;
}

export interface SocExec {
  arch: 'discrete' | 'unified';
  radix: 'int8' | 'q4';
  result: Record<string, number | string> | null;
  rv32: { pc: number; x5: number; x6: number; x7: number; cycles: number; halted: boolean } | null;
  playing: boolean;
  speed: number;
}

export type CadTool = 'select' | 'place' | 'wire' | 'probe';

export interface Probe {
  id: number;
  targetId: string;
  color: string;
  samples: Array<{ t: number; value: number }>;
}

export interface LogicGateNode {
  id: string;
  kind: string;
  label: string;
  radix: number;
  position: [number, number];
  subIcId?: string;
}

export interface LogicWireEdge {
  from: string;
  to: string;
  port: string;
  fromRadix: number;
  toRadix: number;
}

export interface CustomIcRecord {
  format: string;
  icId: string;
  label?: string;
  pins: Array<{ name: string; direction: string; radix: string; voltageLevelsV?: number[] }>;
  radixDomain: string;
  implementation: Record<string, unknown>;
  macroModel: Record<string, unknown>;
  footprint: { kind: string; dimensionsUm: { w: number; h: number }; parametricSpecRef?: string };
  verification: { status: string; checkedAt: string; solver: string };
  contentSeal: string;
}

export interface BoardComponentRecord {
  id: string;
  kind: 'resistor' | 'led' | 'capacitor' | 'button';
  label: string;
  valueOhm?: number;
  forwardV?: number;
  seriesOhm?: number;
  color?: string;
  pressed?: boolean;
  pinA: string;
  pinB: string;
  rotationDeg?: number;
}

export interface BoardJumperRecord {
  id: string;
  from: string;
  to: string;
  color: string;
}

export interface BoardWorkspaceState {
  viewMode: 'breadboard' | 'schematic' | 'pcb';
  supplyV: number;
  components: BoardComponentRecord[];
  jumpers: BoardJumperRecord[];
  selectedProbeNet: string;
  probeNet?: string;
  pcbAssembly?: Record<string, unknown> | null;
  workspaceSources?: Record<string, string>;
  schematicPositions?: Record<string, { x: number; y: number }>;
  simulatedNetVoltages?: Record<string, number>;
  undoStack: string[];
  redoStack: string[];
}

export interface CustomAlphabetRecord {
  name: string;
  symbols: string[];
  voltagesV?: number[];
}

export interface CustomOperatorRecord {
  name: string;
  arity: number;
  table: number[];
  expr?: string;
}

export interface LogicWorkspaceState {
  family: string;
  customRadix: number;
  customAlphabet?: CustomAlphabetRecord | null;
  customOperators?: CustomOperatorRecord[];
  gates: LogicGateNode[];
  wires: LogicWireEdge[];
  inputs: { a: number; b: number };
  customIcs: CustomIcRecord[];
  instantiatedIcs: Array<{
    instanceId: string;
    icId: string;
    label: string;
    radixDomain: string;
    pinCount: number;
    widthUm: number;
    heightUm: number;
    position: [number, number];
  }>;
  selectedIcId: string | null;
  alu: { family: string; opcode: string; operandA: number; operandB: number };
  lastRefusal: string | null;
  undoStack: string[];
  redoStack: string[];
}

export interface StudioConfigsState {
  arduino?: {
    boardProfile: 'uno_r3' | 'nano' | 'pro_mini_3v3';
  };
  mixedSignal?: {
    presetId: string;
    driverKind: 'avr_pwm' | 'verilog_rtl';
    loadTopology: 'rc_lowpass' | 'rc_divider' | 'rl_inductive';
    pwmDuty: number;
    rOhm: number;
    cNf: number;
    lUh: number;
    vddV: number;
    rThetaCW: number;
    verilogSource: string;
    rtlOutputPin: string;
  };
  tapeout?: {
    flowMode: 'stdcell' | 'rtl2gds';
    cellKind: string;
    rtlPresetId: string;
    verilogSource: string;
    clockPeriodPs: number;
    wNNm: number;
    wPNm: number;
  };
  chip?: {
    tab: 'cpu' | 'gpu' | 'tpu' | 'noc' | 'tapeout' | 'custom_isa' | 'freeform_layout' | 'v3_engines';
    cpuProg: 'asm' | 'cbinary';
    cpuMaxCycles: string;
    gpuLanes: string;
    gpuWarpWidth: string;
    gpuSeed: string;
    gpuDivMod: string;
    tpuMode: 'int8' | 'q4';
    tpuM: string;
    tpuN: string;
    tpuK: string;
    tpuGridP: string;
    nocArch: 'unified' | 'discrete';
    nocDim: string;
    dvfsTempC: string;
  };
  quantum?: {
    tab: 'qasm' | 'hybrid' | 'qec' | 'mps' | 'qpu_design' | 'hamiltonian' | 'fullstack' | 'v3_stack';
    modality: 'fridge' | 'mzi' | 'tweezer';
    qasmPreset: string;
    qasmSource: string;
    qasmSeed: number;
    qasmFidelity: number;
    hybridProgram: 'feedback' | 'bell' | 'ghz';
    hybridQubits: number;
    hybridClockMhz: number;
    hybridDriveUw: number;
    hybridSeed: number;
    qecDistance: number;
    qecFrameQubits: number;
    qecDecoder: 'mwpm' | 'union_find' | 'lookup';
    qecP: number;
    qecTrials: number;
    qecSeed: number;
    mpsQubits: number;
    mpsChiMax: number;
    mpsCircuit: 'ghz' | 'random' | 'product';
    mpsLayers: number;
    mpsSeed: number;
  };
  coInventor?: {
    domain: 'quantum' | 'silicon' | 'soc';
    seed: number;
    spsaIterations: number;
    nmIterations: number;
    evalBudget: number;
    initialParams: number[];
  };
}

export interface ProjectStatusRecord {
  seq: number;
  kind: 'saved' | 'opened' | 'refused';
  name: string;
  sha: string | null;
  wires: number;
  hasPcbAssembly?: boolean;
  message: string;
  at: string;
}

export interface LabState {
  placingKind: string;
  pendingWireFrom: string | null;
  probes: Probe[];
  activeTool: CadTool;
  dockOpen: boolean;
  dockTab: 'scope' | 'autopsy' | 'ai' | 'bloch';
  playing: boolean;
  ortho: boolean;
  graphicsPreset: 'ultra' | 'high' | 'medium' | 'low';
  hover: { name: string; meta: string; x: number; y: number } | null;
  cursor: { x: number; y: number; z: number } | null;
  workspace: 'quantum' | 'silicon' | 'logic' | 'soc' | 'board' | 'multiphysics' | 'library';
  logic: LogicWorkspaceState;
  board: BoardWorkspaceState;
  studioConfigs?: StudioConfigsState;
  blochOverlay: boolean;
  soc: SocExec;
  sandboxOpen: boolean;
  sandboxComponents: SandboxComponent[];
  wires?: Array<{ from: string; to: string }>;
  scratchpad: Record<ScratchpadWorkspaceId, WorkspaceScratchpadState>;
  selectedScratchpadId: string | null;
  crossProbe: { componentId: string | null; netId: string | null; source: 'schematic' | 'pcb' | 'mask' | '3d' | null; frameSeq: number };
  drilldown: MultiScaleDrilldownState;
  sandboxLoaded: boolean;
  activeBay: BayId;
  inspectorOpen: boolean;
  bay1Mode: Bay1Mode;
  peelMode: 'assembled' | 'exploded';
  peelDepth: number; // 0 = Metal 3 (top) … 11 = substrate
  npuAttached: boolean;
  libraryOpen: boolean;
  integrity: { verified: number; total: number; allVerified: boolean; done: boolean };
  fps: number;
  thermalView: boolean;
  replayOpen: boolean;
  toast: string | null;
  projectStatus: ProjectStatusRecord | null;
  physics: PhysicsHud | null;
  forensic: ForensicState | null;
  autopsyOpen: boolean;
  replayIndex: number | null; // null = live, else scrub position in forensic.replay
  vddSlider: number;
  drivePowerMW: number;
  quantum: QuantumHud | null;
  quantumExp: QuantumExperiment;
  qecCurve: Array<{ p: number; logical: number; bitflip: number }> | null;
  pulseParams: { amplitude: number; sigmaNs: number; beta: number };
}

const initial: LabState = {
  activeBay: 0,
  inspectorOpen: false, // Inspector Drawer starts CLOSED (zero-clutter HUD)
  bay1Mode: 'fridge',
  peelMode: 'assembled',
  peelDepth: 0,
  npuAttached: false,
  libraryOpen: false,
  integrity: { verified: 0, total: 6, allVerified: false, done: false },
  fps: 60,
  thermalView: false,
  replayOpen: false,
  toast: null,
  projectStatus: null,
  physics: null,
  forensic: null,
  autopsyOpen: false,
  replayIndex: null,
  vddSlider: 1.8,
  drivePowerMW: 5,
  quantum: null,
  quantumExp: { running: false, k: 0, total: 110, history: [], bundle: null, finalError: null },
  qecCurve: null,
  pulseParams: { amplitude: 25, sigmaNs: 7.5, beta: 0 },
  activeTool: 'select',
  dockOpen: false,
  dockTab: 'scope',
  playing: true,
  ortho: false,
  graphicsPreset: 'high',
  hover: null,
  cursor: null,
  workspace: 'quantum',
  logic: {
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
  },
  board: {
    viewMode: 'breadboard',
    supplyV: 5.0,
    components: [
      { id: 'r1', kind: 'resistor', label: 'R1', valueOhm: 1000, pinA: 'top+', pinB: 'E10', rotationDeg: 0 },
      { id: 'r2', kind: 'resistor', label: 'R2', valueOhm: 1000, pinA: 'C10', pinB: 'top-', rotationDeg: 90 },
      { id: 'led1', kind: 'led', label: 'LED1', forwardV: 1.8, seriesOhm: 120, color: '#22c55e', pinA: 'B10', pinB: 'F10', rotationDeg: 0 },
    ],
    jumpers: [
      { id: 'j1', from: 'G10', to: 'top-', color: '#1e293b' },
    ],
    selectedProbeNet: 'col_top_10',
    undoStack: [],
    redoStack: [],
  },
  blochOverlay: false,
  placingKind: 'nmos',
  pendingWireFrom: null,
  probes: [],
  sandboxOpen: false,
  sandboxComponents: [],
  scratchpad: {
    silicon: { components: [], wires: [] },
    logic: { components: [], wires: [] },
    soc: { components: [], wires: [] },
    board: { components: [], wires: [] },
    quantum: { components: [], wires: [] },
  },
  selectedScratchpadId: null,
  crossProbe: { componentId: null, netId: null, source: null, frameSeq: 0 },
  drilldown: createInitialDrilldownState({ level: 'die', branch: 'quantum', activeNetId: 'Q0_XY', railVoltageV: 1.8, junctionTempC: 27.0 }),
  sandboxLoaded: false,
  soc: { arch: 'unified', radix: 'int8', result: null, rv32: null, playing: false, speed: 3 },
};

type Listener = () => void;

class Store {
  private state: LabState = initial;
  private listeners = new Set<Listener>();

  get(): LabState {
    return this.state;
  }

  set(patch: Partial<LabState>): void {
    this.state = { ...this.state, ...patch };
    for (const fn of this.listeners) fn();
  }

  subscribe(fn: Listener): () => void {
    this.listeners.add(fn);
    return () => this.listeners.delete(fn);
  }
}

export const store = new Store();

// Read/write hook for the Playwright e2e suite (deterministic CAD-state access).
declare global {
  interface Window {
    __lab?: {
      store: Store;
      worldRef: { current: unknown };
      physicsClient?: { setParams(patch: Record<string, unknown>): void };
    history?: {
      canUndo(workspace: string): boolean;
      canRedo(workspace: string): boolean;
      undoDepth(workspace: string): number;
      redoDepth(workspace: string): number;
      push(command: unknown, ctx: unknown): unknown;
    };
    historyCtx?: unknown;
    projectToScreen?: (obj: unknown) => { x: number; y: number };
    frame?: unknown;
    fpsTrend?: unknown;
    };
  }
}
if (typeof window !== 'undefined') {
  window.__lab = { store, worldRef: { current: null } };
}

let toastTimer: ReturnType<typeof setTimeout> | undefined;
let toastRaf: number | undefined;
let toastSeq = 0;

function scheduleToastClear(expectedSeq: number, durationMs: number): void {
  if (toastTimer) clearTimeout(toastTimer);
  if (toastRaf !== undefined && typeof cancelAnimationFrame === 'function') {
    cancelAnimationFrame(toastRaf);
    toastRaf = undefined;
  }
  const arm = () => {
    toastTimer = setTimeout(() => {
      if (toastSeq === expectedSeq) store.set({ toast: null });
    }, durationMs);
  };
  if (typeof requestAnimationFrame === 'function') {
    toastRaf = requestAnimationFrame(() => {
      toastRaf = undefined;
      arm();
    });
  } else {
    arm();
  }
}

export function flashToast(msg: string, durationMs = 2600): void {
  const seq = ++toastSeq;
  store.set({ toast: msg });
  scheduleToastClear(seq, durationMs);
}

/**
 * Atomically commit a state patch together with a toast notification in a
 * single store emission, arming the auto-clear timer only after the browser
 * paints so software-WebGL stalls never expire completion messages unread.
 */
export function commitWithToast(patch: Partial<LabState>, msg: string, durationMs = 12000): void {
  const seq = ++toastSeq;
  store.set({ ...patch, toast: msg });
  scheduleToastClear(seq, durationMs);
}

export function setCrossProbe(patch: { componentId?: string | null; netId?: string | null; source: 'schematic' | 'pcb' | 'mask' | '3d' }): void {
  const cur = store.get();
  const nextComp = patch.componentId !== undefined ? patch.componentId : cur.crossProbe.componentId;
  const nextNet = patch.netId !== undefined ? patch.netId : cur.crossProbe.netId;
  store.set({
    crossProbe: {
      componentId: nextComp,
      netId: nextNet,
      source: patch.source,
      frameSeq: cur.crossProbe.frameSeq + 1,
    },
    ...(patch.componentId !== undefined ? { selectedScratchpadId: patch.componentId } : {}),
  });
}
