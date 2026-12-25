export type ScratchpadWorkspaceId = 'silicon' | 'logic' | 'soc' | 'board' | 'quantum';
export type PinDomain = 'electrical' | 'logic' | 'thermal' | 'mechanical' | 'quantum_rf' | 'acausal';

export interface ScratchpadPinSpec {
  name: string;
  domain: PinDomain;
  width: number;
  radix?: number;
  direction?: 'in' | 'out' | 'inout' | 'power';
  acausalDomain?: string;
}

export interface ScratchpadCatalogEntry {
  kind: string;
  label: string;
  category: string;
  defaultNodes: string[];
  pins?: ScratchpadPinSpec[];
  defaultParams: Record<string, unknown>;
  backingLanguage?: string | null;
  backingSource?: string | null;
  colorHex: number;
  size: [number, number, number];
}

export interface ScratchpadComponent {
  id: string;
  kind: string;
  label?: string;
  params?: Record<string, unknown>;
  nodes: string[];
  pins?: ScratchpadPinSpec[];
  position: [number, number];
  rotationDeg?: number;
  mirroredX?: boolean;
  backingSource?: string | null;
  macroId?: string;
  paramOverrides?: Record<string, unknown>;
}

export interface ScratchpadWire {
  from: string;
  to: string;
  fromPin?: string;
  toPin?: string;
  domain?: PinDomain;
  width?: number;
  busName?: string;
  waypoints?: Array<[number, number]>;
}

export interface WorkspaceScratchpadState {
  components: ScratchpadComponent[];
  wires: ScratchpadWire[];
}

export type ScratchpadMap = Record<ScratchpadWorkspaceId, WorkspaceScratchpadState>;

export interface ScratchpadErcIssue {
  severity: 'error' | 'warning';
  code: string;
  message: string;
}

export interface ScratchpadErcReport {
  clean: boolean;
  errorCount: number;
  warningCount: number;
  issues: ScratchpadErcIssue[];
}

export const SCRATCHPAD_WORKSPACES: readonly ScratchpadWorkspaceId[];
export const SCRATCHPAD_GRID_STEP: number;
export const PIN_DOMAINS: readonly PinDomain[];
export const SCRATCHPAD_CATALOG: Record<ScratchpadWorkspaceId, ScratchpadCatalogEntry[]>;

export function isScratchpadWorkspace(ws: string): ws is ScratchpadWorkspaceId;
export function createEmptyWorkspaceScratchpad(): WorkspaceScratchpadState;
export function createEmptyScratchpadMap(): ScratchpadMap;
export function getCatalogForWorkspace(workspace: string): ScratchpadCatalogEntry[];
export function lookupCatalogEntry(workspace: string, kind: string): ScratchpadCatalogEntry;
export function snapCoord(value: number, step?: number): number;
export function sanitizeComponentId(raw: string, fallback?: string): string;
export function nextUniqueComponentId(existingComponents: ScratchpadComponent[], kind: string): string;
export function parseBusSpec(raw: string): { name: string; msb: number; lsb: number; width: number; isBus: boolean };
export function normalizeComponentPins(
  workspace: string,
  nodes: string[],
  explicitPins?: ScratchpadPinSpec[] | null,
  params?: Record<string, unknown>
): ScratchpadPinSpec[];
export function createCustomComponentTemplate(spec: {
  kind?: string;
  label?: string;
  workspace?: ScratchpadWorkspaceId;
  nodes?: string[];
  pins?: ScratchpadPinSpec[];
  params?: Record<string, unknown>;
  backingLanguage?: string;
  backingSource?: string;
  colorHex?: number;
  size?: [number, number, number];
}): ScratchpadCatalogEntry;
export function createScratchpadComponent(
  workspace: string,
  kind: string,
  opts?: {
    id?: string;
    label?: string;
    nodes?: string[];
    pins?: ScratchpadPinSpec[];
    params?: Record<string, unknown>;
    position?: [number, number];
    snap?: boolean;
    rotationDeg?: number;
    mirroredX?: boolean;
    backingSource?: string;
    template?: ScratchpadCatalogEntry;
    existingComponents?: ScratchpadComponent[];
  }
): ScratchpadComponent;
export function placeScratchpadComponent(
  wsState: WorkspaceScratchpadState,
  component: ScratchpadComponent
): WorkspaceScratchpadState;
export function updateScratchpadComponent(
  wsState: WorkspaceScratchpadState,
  id: string,
  patch: Partial<Pick<ScratchpadComponent, 'kind' | 'label' | 'nodes' | 'pins' | 'params' | 'position' | 'rotationDeg' | 'mirroredX' | 'backingSource'>> & { snap?: boolean }
): WorkspaceScratchpadState;
export function deleteScratchpadComponent(
  wsState: WorkspaceScratchpadState,
  id: string
): WorkspaceScratchpadState;
export function computeManhattanWaypoints(posA: [number, number], posB: [number, number]): Array<[number, number]>;
export function connectScratchpadWire(
  wsState: WorkspaceScratchpadState,
  fromId: string,
  toId: string
): WorkspaceScratchpadState;
export function arePinDomainsCompatible(pinA: ScratchpadPinSpec, pinB: ScratchpadPinSpec): boolean;
export function connectScratchpadPin(
  wsState: WorkspaceScratchpadState,
  opts: {
    fromId: string;
    fromPin: string;
    toId: string;
    toPin: string;
    busName?: string;
    workspace?: ScratchpadWorkspaceId;
  }
): WorkspaceScratchpadState;
export function disconnectScratchpadWire(
  wsState: WorkspaceScratchpadState,
  fromId: string,
  toId: string,
  fromPin?: string,
  toPin?: string
): WorkspaceScratchpadState;
export function transformScratchpadComponents(
  wsState: WorkspaceScratchpadState,
  ids: string[],
  opts?: { action?: 'copy' | 'move' | 'rotate90' | 'mirrorX' | 'mirrorZ'; dx?: number; dz?: number; snap?: boolean }
): WorkspaceScratchpadState;
export function evaluateScratchpadErc(wsState: WorkspaceScratchpadState, workspace?: ScratchpadWorkspaceId): ScratchpadErcReport;
export function compileScratchpadToKernelPayload(
  wsState: WorkspaceScratchpadState,
  workspace: ScratchpadWorkspaceId,
  opts?: { vddV?: number; moduleName?: string }
): Record<string, unknown>;
export function summarizeScratchpad(wsState: WorkspaceScratchpadState, workspace?: ScratchpadWorkspaceId): {
  componentCount: number;
  wireCount: number;
  busCount: number;
  uniqueNodes: string[];
  unconnectedIds: string[];
  erc: ScratchpadErcReport;
};