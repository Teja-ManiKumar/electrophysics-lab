export interface HeatTraceOverlay {
  id: string;
  tempC: number;
  deltaC: number;
  colorHex: number;
  x1: number;
  z1: number;
  x2: number;
  z2: number;
  overTemp: boolean;
}

export interface DrcHaloOverlay {
  id: string;
  rule: string;
  severity: string;
  message: string;
  x: number;
  z: number;
  radius: number;
  colorHex: number;
}

export interface RotorOverlay {
  omegaRadS: number;
  tempC: number;
  colorHex: number;
  stalled: boolean;
}

export interface BoardPhysicsOverlay {
  kind: 'pcb' | 'mech';
  maxTempC: number;
  heatTraces: HeatTraceOverlay[];
  drcHalos: DrcHaloOverlay[];
  rotor: RotorOverlay | null;
}

export function thermalColorHex(tempC: number): number;
export function buildPcbOverlayFromResponse(data: Record<string, unknown> | null | undefined): BoardPhysicsOverlay | null;
export function buildMechOverlayFromResponse(data: Record<string, unknown> | null | undefined): BoardPhysicsOverlay | null;