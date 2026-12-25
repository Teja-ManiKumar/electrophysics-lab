export type ScaleLevel = 'system' | 'pcb' | 'package' | 'die' | 'device';
export type ScaleBranch = 'silicon' | 'quantum';
export type DeviceTrack = 'transistor' | 'gate';

export interface ScaleDescriptor {
  level: ScaleLevel;
  label: string;
  scaleLabel: string;
  workspace: 'board' | 'soc' | 'silicon' | 'quantum' | 'logic';
  boardViewMode?: 'breadboard' | 'schematic' | 'pcb';
  packageViewMode?: 'closed' | 'cutaway' | 'exploded';
  siliconViewMode?: 'wafer' | 'q4-stack';
  bay1Mode?: 'fridge' | 'mzi' | 'tweezer';
  solver: string;
  cameraTarget: [number, number, number];
  cameraRadius: number;
}

export interface ScaleHandoffRecord {
  fromLevel: ScaleLevel;
  toLevel: ScaleLevel;
  fromSolver: string;
  toSolver: string;
  preservedNet: string;
  canonicalNet: string;
  railVoltageV: number;
  junctionTempC: number;
  continuitySeal: string;
}

export interface MultiScaleDrilldownState {
  seq: number;
  level: ScaleLevel;
  branch: ScaleBranch;
  deviceTrack: DeviceTrack;
  activeNetId: string;
  mappedNet: string;
  activeComponentId: string | null;
  railVoltageV: number;
  junctionTempC: number;
  activeSolver: string;
  connectedPorts: string[];
  continuitySeal: string;
  handoffHistory: ScaleHandoffRecord[];
}

export interface SolverHandoffPayload {
  solver: string;
  workspace: ScaleDescriptor['workspace'];
  boundaryConditions: {
    vddV: number;
    junctionTempC: number;
    activeNet: string;
    canonicalNet: string;
    ports: string[];
  };
  continuityPreserved: boolean;
  continuitySeal: string;
}

export const SCALE_LEVELS: readonly ScaleLevel[];
export const SCALE_BRANCHES: readonly ScaleBranch[];
export const DEVICE_TRACKS: readonly DeviceTrack[];

export function isScaleLevel(level: string): level is ScaleLevel;
export function scaleLevelIndex(level: ScaleLevel): number;
export function getScaleDescriptor(
  level: ScaleLevel,
  opts?: { branch?: ScaleBranch; deviceTrack?: DeviceTrack }
): ScaleDescriptor;
export function createInitialDrilldownState(opts?: {
  level?: ScaleLevel;
  branch?: ScaleBranch;
  deviceTrack?: DeviceTrack;
  activeNetId?: string;
  activeComponentId?: string | null;
  railVoltageV?: number;
  junctionTempC?: number;
  scratchpad?: unknown;
}): MultiScaleDrilldownState;
export function computeNetlistContinuity(
  sourceNet: string,
  fromLevel: ScaleLevel,
  toLevel: ScaleLevel,
  railVoltageV: number,
  junctionTempC: number,
  scratchpad?: unknown
): {
  canonicalNet: string;
  fromNet: string;
  mappedNet: string;
  boundaryPorts: string[];
  continuityPreserved: boolean;
  continuitySeal: string;
};
export function transitionScaleLevel(
  currentState: MultiScaleDrilldownState,
  targetLevel: ScaleLevel,
  opts?: {
    branch?: ScaleBranch;
    deviceTrack?: DeviceTrack;
    activeNetId?: string;
    activeComponentId?: string | null;
    railVoltageV?: number;
    junctionTempC?: number;
    scratchpad?: unknown;
  }
): {
  state: MultiScaleDrilldownState;
  descriptor: ScaleDescriptor;
  solverHandoff: SolverHandoffPayload;
};
export function stepScaleDown(
  currentState: MultiScaleDrilldownState,
  opts?: {
    branch?: ScaleBranch;
    deviceTrack?: DeviceTrack;
    activeNetId?: string;
    railVoltageV?: number;
    junctionTempC?: number;
    scratchpad?: unknown;
  }
): {
  state: MultiScaleDrilldownState;
  descriptor: ScaleDescriptor;
  solverHandoff: SolverHandoffPayload;
};
export function stepScaleUp(
  currentState: MultiScaleDrilldownState,
  opts?: {
    branch?: ScaleBranch;
    deviceTrack?: DeviceTrack;
    activeNetId?: string;
    railVoltageV?: number;
    junctionTempC?: number;
    scratchpad?: unknown;
  }
): {
  state: MultiScaleDrilldownState;
  descriptor: ScaleDescriptor;
  solverHandoff: SolverHandoffPayload;
};
export function resolveLevelFromWorkspace(
  workspace: string,
  submodes?: { boardViewMode?: string; siliconViewMode?: string }
): ScaleLevel;
export interface LiveBoundaryGraph {
  canonicalNet: string;
  revision: number;
  boundaryStatus: 'CONVERGED' | 'BOUNDARY_STALE';
  vUpperV: number;
  vLowerV: number;
  zPkgOhm: number;
  tUpperC: number;
  tLowerC: number;
  rThIntCPerW: number;
  transistorWUm: number;
  transistorLUm: number;
  deviceCount: number;
  iPortA: number;
  qDieW: number;
  pBoardTotalW: number;
  tArrDiePs: number;
  tIoPs: number;
  tFlightTracePs: number;
  tArrBoardPs: number;
  electricalMismatchRel: number;
  thermalMismatchRel: number;
}

export const BOUNDARY_STATUS: { readonly CONVERGED: 'CONVERGED'; readonly BOUNDARY_STALE: 'BOUNDARY_STALE' };
export function createLiveBoundaryGraph(opts?: Partial<LiveBoundaryGraph>): LiveBoundaryGraph;
export function markBoundaryStale(graph: LiveBoundaryGraph, patch?: Partial<LiveBoundaryGraph>): LiveBoundaryGraph;
export function buildMultiScaleHandoffPayload(
  graph: LiveBoundaryGraph,
  fromLevel: ScaleLevel,
  toLevel: ScaleLevel,
  mappedPorts: string[]
): Record<string, unknown>;
export function applySolvedBoundaryResult(graph: LiveBoundaryGraph, kernelData: Record<string, unknown> | null): LiveBoundaryGraph;