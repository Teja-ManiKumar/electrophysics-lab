export interface LogicThresholdPreset {
  readonly label: string;
  readonly vLow: number;
  readonly vHigh: number;
}

export declare const LOGIC_THRESHOLD_PRESETS: {
  readonly cmos_5v: LogicThresholdPreset;
  readonly cmos_3v3: LogicThresholdPreset;
  readonly ttl_5v: LogicThresholdPreset;
};

export interface FuncGenConfig {
  id: string;
  kind?: 'funcgen';
  outNet: string;
  refNet?: string;
  waveform: 'SINE' | 'SQUARE' | 'TRIANGLE' | 'PULSE' | 'DC';
  freqHz: number;
  amplitudeV: number;
  offsetV?: number;
  dutyPct?: number;
  rOutOhm?: number;
}

export interface DmmConfig {
  id: string;
  kind?: 'dmm';
  mode: 'DC_V' | 'AC_RMS_V' | 'CURRENT_MA' | 'RESISTANCE_OHM' | 'CONTINUITY';
  posNet: string;
  negNet?: string;
  shuntOhm?: number;
  testResistanceOhm?: number;
}

export interface OscilloscopeChannelConfig {
  id: string;
  net: string;
  coupling?: 'DC' | 'AC';
  scaleVPerDiv?: number;
  offsetV?: number;
}

export interface OscilloscopeConfig {
  id: string;
  kind?: 'oscilloscope';
  channels: OscilloscopeChannelConfig[];
  triggerChannel?: string;
  triggerLevelV?: number;
  triggerEdge?: 'rising' | 'falling';
}

export interface LogicAnalyzerChannelConfig {
  id: string;
  net: string;
}

export interface LogicAnalyzerConfig {
  id: string;
  kind?: 'logic_analyzer';
  channels: LogicAnalyzerChannelConfig[];
  thresholdPreset?: 'cmos_5v' | 'cmos_3v3' | 'ttl_5v';
  vLow?: number;
  vHigh?: number;
}

export type VirtualInstrumentConfig =
  | (FuncGenConfig & { kind: 'funcgen' })
  | (DmmConfig & { kind: 'dmm' })
  | (OscilloscopeConfig & { kind: 'oscilloscope' })
  | (LogicAnalyzerConfig & { kind: 'logic_analyzer' });

export interface NetSamplePoint {
  timeS: number;
  nodeVoltages: Record<string, number>;
}

export declare function evalFuncGenAt(config: FuncGenConfig, timeS?: number): number;
export declare function stampFuncGenElements(
  config: FuncGenConfig,
  timeS?: number,
  availableNodes?: string[]
): {
  id: string;
  outNet: string;
  refNet: string;
  rOutOhm: number;
  openCircuitV: number;
  addedNodes: string[];
  elements: Array<Record<string, unknown>>;
};
export declare function measureDmm(
  config: DmmConfig,
  telemetry?: {
    availableNodes?: string[];
    nodeVoltages?: Record<string, number>;
    samples?: NetSamplePoint[];
    elementResistanceOhm?: number;
  }
): Record<string, unknown>;
export declare function captureOscilloscope(
  config: OscilloscopeConfig,
  samples?: NetSamplePoint[],
  availableNodes?: string[]
): Record<string, unknown>;
export declare function captureLogicAnalyzer(
  config: LogicAnalyzerConfig,
  samples?: NetSamplePoint[],
  availableNodes?: string[]
): Record<string, unknown>;
export declare function validateInstrumentRack(
  instruments?: VirtualInstrumentConfig[],
  availableNodes?: string[]
): { ok: boolean; errors: string[] };
export declare function evaluateInstrumentRack(
  instruments?: VirtualInstrumentConfig[],
  telemetry?: {
    availableNodes?: string[];
    nodeVoltages?: Record<string, number>;
    samples?: NetSamplePoint[];
    timeS?: number;
    elementResistanceOhm?: number;
  }
): { ok: boolean; errors: string[]; readouts: Record<string, Record<string, unknown>> };