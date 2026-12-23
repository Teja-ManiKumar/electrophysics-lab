export type ScratchpadWorkspaceId = 'silicon' | 'logic' | 'soc' | 'board' | 'quantum';

export interface ScratchpadCatalogEntry {
  kind: string;
  label: string;
  category: string;
  defaultNodes: string[];
  defaultParams: Record<string, unknown>;
  colorHex: number;
  size: [number, number, number];
}

export interface ScratchpadComponent {
  id: string;
  kind: string;
  label?: string;
  params?: Record<string, unknown>;
  nodes: string[];
  position: [number, number];
}

export interface ScratchpadWire {
  from: string;
  to: string;
}

export interface WorkspaceScratchpadState {
  components: ScratchpadComponent[];
  wires: ScratchpadWire[];
}

export type ScratchpadMap = Record<ScratchpadWorkspaceId, WorkspaceScratchpadState>;

export const SCRATCHPAD_WORKSPACES: readonly ScratchpadWorkspaceId[];
export const SCRATCHPAD_GRID_STEP: number;
export const SCRATCHPAD_CATALOG: Record<ScratchpadWorkspaceId, ScratchpadCatalogEntry[]>;

export function isScratchpadWorkspace(ws: string): ws is ScratchpadWorkspaceId;
export function createEmptyWorkspaceScratchpad(): WorkspaceScratchpadState;
export function createEmptyScratchpadMap(): ScratchpadMap;
export function getCatalogForWorkspace(workspace: string): ScratchpadCatalogEntry[];
export function lookupCatalogEntry(workspace: string, kind: string): ScratchpadCatalogEntry;
export function snapCoord(value: number, step?: number): number;
export function sanitizeComponentId(raw: string, fallback?: string): string;
export function nextUniqueComponentId(existingComponents: ScratchpadComponent[], kind: string): string;
export function createScratchpadComponent(
  workspace: string,
  kind: string,
  opts?: {
    id?: string;
    label?: string;
    nodes?: string[];
    params?: Record<string, unknown>;
    position?: [number, number];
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
  patch: Partial<Pick<ScratchpadComponent, 'kind' | 'label' | 'nodes' | 'params' | 'position'>>
): WorkspaceScratchpadState;
export function deleteScratchpadComponent(
  wsState: WorkspaceScratchpadState,
  id: string
): WorkspaceScratchpadState;
export function connectScratchpadWire(
  wsState: WorkspaceScratchpadState,
  fromId: string,
  toId: string
): WorkspaceScratchpadState;
export function disconnectScratchpadWire(
  wsState: WorkspaceScratchpadState,
  fromId: string,
  toId: string
): WorkspaceScratchpadState;
export function summarizeScratchpad(wsState: WorkspaceScratchpadState): {
  componentCount: number;
  wireCount: number;
  uniqueNodes: string[];
  unconnectedIds: string[];
};