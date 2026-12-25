import type { RankedFailureAttribution, YieldReportData } from '../../desktop/contracts.js';

export type PinpointWorkspaceId = 'silicon' | 'logic' | 'soc' | 'board' | 'quantum';
export type PinpointFxKind = 'arc' | 'melt' | 'smoke' | 'quench' | null;

export interface ActiveDesignStressSpec {
  designId?: string;
  devices: Array<{
    componentId: string;
    netId: string;
    kind?: string;
    vStressV?: number;
    soaLimitV?: number;
    calibrated?: boolean;
    position3d?: [number, number, number];
  }>;
  traces: Array<{
    traceId: string;
    netId: string;
    currentA: number;
    widthMm?: number;
    thicknessUm?: number;
    ampacityLimitA?: number;
    position3d?: [number, number, number];
  }>;
}

export interface FaultPinpointTarget {
  workspace: PinpointWorkspaceId;
  componentId: string;
  nodeId: string;
  domain: string;
  label: string;
  physicalMechanism: string;
  worstCorner: string;
  failingTrials: number;
  maxMarginShortfall: number;
  unit: string;
  fxKind: PinpointFxKind;
  beaconHex: number;
  severity: 'critical' | 'high' | 'warning';
  cameraFocusTarget: [number, number, number];
}

export interface StressPinpointSummary {
  status: string;
  isUnknown: boolean;
  buildSuccessPct: number | null;
  wilsonLowPct: number | null;
  wilsonHighPct: number | null;
  totalTrials: number;
  passingTrials: number;
  primaryFault: FaultPinpointTarget | null;
  allFaults: FaultPinpointTarget[];
  unknownReason: string | null;
  validationTier: string;
  unmodeledRisks: string[];
}

export function extractActiveDesignFromStore(state: unknown): ActiveDesignStressSpec;
export function resolveFailureTarget(
  item: RankedFailureAttribution,
  activeDesign?: ActiveDesignStressSpec | null
): FaultPinpointTarget;
export function buildOneClickStressRequest(opts?: {
  workspace?: string;
  labScope?: string;
  deviceFamily?: string;
  trials?: number;
  seed?: number;
  cornerMode?: string;
  nominalTempC?: number;
  tempSigmaC?: number;
  nominalVddV?: number;
  supplyRipple?: string;
  maxDelayPs?: number;
  radix?: number;
  minNoiseMarginV?: number;
  drivePowerMW?: number;
  uncalibratedComponents?: string[];
  activeDesign?: ActiveDesignStressSpec;
  verifiedCalibrationSha256?: string | null;
}): Record<string, unknown>;
export function pinpointFromYieldReport(
  report: YieldReportData,
  activeDesign?: ActiveDesignStressSpec | null
): StressPinpointSummary;