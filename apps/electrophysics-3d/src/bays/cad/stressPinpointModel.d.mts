import type { RankedFailureAttribution, YieldReportData } from '../../desktop/contracts.js';

export type PinpointWorkspaceId = 'silicon' | 'logic' | 'soc' | 'board' | 'quantum';
export type PinpointFxKind = 'arc' | 'melt' | 'smoke' | 'quench' | null;

export interface FaultPinpointTarget {
  workspace: PinpointWorkspaceId;
  componentId: string;
  nodeId: string;
  domain: string;
  label: string;
  worstCorner: string;
  failingTrials: number;
  maxMarginShortfall: number;
  unit: string;
  fxKind: PinpointFxKind;
  beaconHex: number;
  severity: 'critical' | 'high' | 'warning';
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
}

export function resolveFailureTarget(item: RankedFailureAttribution): FaultPinpointTarget;
export function buildOneClickStressRequest(opts?: {
  workspace?: string;
  deviceFamily?: string;
  trials?: number;
  seed?: number;
  nominalTempC?: number;
  tempSigmaC?: number;
  nominalVddV?: number;
  supplyRipple?: string;
  maxDelayPs?: number;
  radix?: number;
  minNoiseMarginV?: number;
  drivePowerMW?: number;
  uncalibratedComponents?: string[];
}): Record<string, unknown>;
export function pinpointFromYieldReport(report: YieldReportData): StressPinpointSummary;