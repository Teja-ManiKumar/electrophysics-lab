export interface InvParamDecl {
  name: string;
  value: number;
  unit: string;
}

export interface InvStateDecl {
  name: string;
  initial: number;
  unit: string;
  odeExpr: string;
  min?: number | null;
  max?: number | null;
}

export interface InvAlgebraicDecl {
  name: string;
  initial: number;
  unit: string;
  residualExpr: string;
}

export interface InvDriveSpec {
  kind: 'dc' | 'sine' | 'pulse' | 'ramp' | string;
  amplitudeV: number;
  offsetV: number;
  freqHz: number;
}

export interface ComponentInventionDraft {
  component: {
    name: string;
    terminals: string[];
    params: InvParamDecl[];
    states: InvStateDecl[];
    algebraicVars: InvAlgebraicDecl[];
    terminalCurrents: Record<string, string>;
    strictUnits: boolean;
  };
  sweepTerminal: string;
  vStart: number;
  vEnd: number;
  sweepPoints: number;
  fixedVoltages: Record<string, number>;
  tempC: number;
  transientDrive: InvDriveSpec;
  dtS: number;
  transientSteps: number;
}

export interface ComponentInventionPreset {
  id: string;
  title: string;
  description: string;
  request: ComponentInventionDraft;
}

export type AgingMechanismKind = 'interconnect_em' | 'gate_oxide_tddb' | 'mosfet_bti';

export interface AgingComponentDraft {
  id: string;
  mechanism: AgingMechanismKind;
  r0Ohm?: number;
  currentA?: number;
  crossSectionUm2?: number;
  lengthUm?: number;
  blechCritAPerCm?: number;
  emAHours?: number;
  emN?: number;
  emEaEv?: number;
  oxideFieldMvPerCm?: number;
  tddbAHours?: number;
  tddbGammaCmPerMv?: number;
  tddbEaEv?: number;
  btiAV?: number;
  btiTimeExp?: number;
  btiEaEv?: number;
  vthShiftLimitV?: number;
  rThCPerW?: number;
  tMaxC?: number;
  emResistanceGain?: number;
}

export type AgingEdgeCoupling =
  | { kind: 'current_redistribution'; multiplier: number }
  | { kind: 'thermal_coupling'; deltaTCPerW: number }
  | { kind: 'voltage_surge'; fieldMultiplier: number }
  | { kind: 'rail_dependency' };

export interface AgingEdgeDraft {
  from: string;
  to: string;
  coupling: AgingEdgeCoupling;
}

export interface ProgressiveAgingDraft {
  tAmbC: number;
  dtHours: number;
  steps: number;
  components: AgingComponentDraft[];
  edges: AgingEdgeDraft[];
}

export interface ProgressiveAgingPreset {
  id: string;
  title: string;
  description: string;
  request: ProgressiveAgingDraft;
}

export const SUPPORTED_SI_UNITS: readonly string[];
export const COMPONENT_INVENTION_PRESETS: Readonly<Record<string, ComponentInventionPreset>>;
export const PROGRESSIVE_AGING_PRESETS: Readonly<Record<string, ProgressiveAgingPreset>>;

export function validateComponentInventionDraft(req: ComponentInventionDraft): {
  valid: boolean;
  errors: string[];
};

export function validateAgingGraphDraft(req: ProgressiveAgingDraft): {
  valid: boolean;
  errors: string[];
};

export function exportInventedComponentBundle(
  request: ComponentInventionDraft,
  kernelReport?: Record<string, unknown> | null,
): string;