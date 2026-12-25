import type {
  PinDomain,
  ScratchpadComponent,
  ScratchpadWire,
  ScratchpadWorkspaceId,
  WorkspaceScratchpadState,
} from './freeformScratchpadModel.mjs';

export interface MacroPortBinding {
  compId: string;
  pin: string;
}

export interface SubcircuitPortSpec {
  name: string;
  domain: PinDomain;
  width: number;
  radix: number;
  direction: 'in' | 'out' | 'inout' | 'power';
  internalCompId: string;
  internalPin: string;
  bindings: MacroPortBinding[];
}

export interface SubcircuitDefinition {
  format: string;
  provenance: string;
  id: string;
  name: string;
  workspace: ScratchpadWorkspaceId;
  defaultParams: Record<string, unknown>;
  ports: SubcircuitPortSpec[];
  components: ScratchpadComponent[];
  wires: ScratchpadWire[];
  symbol2D: {
    width: number;
    height: number;
    pins: Array<{ name: string; side: string; offset: [number, number] }>;
  };
  enclosure3D: {
    size: [number, number, number];
    colorHex: number;
    pins: Array<{ name: string; side: string; offset: [number, number, number] }>;
  };
  contentHash: string;
}

export type MacroLibrary = Record<string, SubcircuitDefinition>;

export interface FlattenedHierarchy {
  components: ScratchpadComponent[];
  wires: ScratchpadWire[];
  traceMap: Record<string, { hierarchyPath: string[]; localId: string; kind: string }>;
  primitiveCount: number;
  wireCount: number;
}

export const SUBCIRCUIT_FORMAT: string;
export const SUBCIRCUIT_PROVENANCE: string;
export const MAX_HIERARCHY_DEPTH: number;

export function generateMacroSymbolAndEnclosure(ports: SubcircuitPortSpec[]): {
  symbol2D: SubcircuitDefinition['symbol2D'];
  enclosure3D: SubcircuitDefinition['enclosure3D'];
};

export function createSubcircuitMacro(spec: {
  id?: string;
  name?: string;
  workspace?: ScratchpadWorkspaceId;
  defaultParams?: Record<string, unknown>;
  ports?: Array<Partial<SubcircuitPortSpec> & { name: string; internalCompId: string; internalPin: string }>;
  components: ScratchpadComponent[];
  wires: ScratchpadWire[];
}): SubcircuitDefinition;

export function createMacroLibrary(initialMacros?: SubcircuitDefinition[]): MacroLibrary;
export function registerSubcircuitMacro(library: MacroLibrary, macro: SubcircuitDefinition): MacroLibrary;
export function detectMacroCycles(library: MacroLibrary): { hasCycle: boolean; cyclePath: string[] };
export function validateMacroLibrary(library: MacroLibrary): boolean;

export function instantiateSubcircuitMacro(
  macro: SubcircuitDefinition,
  opts?: {
    id?: string;
    label?: string;
    position?: [number, number];
    paramOverrides?: Record<string, unknown>;
    existingComponents?: ScratchpadComponent[];
  }
): ScratchpadComponent;

export function flattenScratchpadHierarchy(
  wsState: WorkspaceScratchpadState,
  library?: MacroLibrary,
  opts?: { maxDepth?: number }
): FlattenedHierarchy;

export function evaluateFlatLogicGraph(
  flatGraph: FlattenedHierarchy,
  externalInputs?: Record<string, number>,
  outputBindings?: Record<string, { compId: string; pin: string }>
): Record<string, number>;

export function exportFlattenedLogicVerilog(
  moduleName: string,
  flatGraph: FlattenedHierarchy,
  inputBindings: Record<string, Array<{ compId: string; pin: string }>>,
  outputBindings: Record<string, { compId: string; pin: string }>
): string;

export function exportSubcircuitToLanguage(
  macro: SubcircuitDefinition,
  language: 'spice' | 'verilog' | 'qasm' | 'acausal'
): string;