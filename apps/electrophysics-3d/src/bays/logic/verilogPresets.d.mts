export interface VerilogRtlPreset {
  id: string;
  label: string;
  clockPeriodPs: number;
  gateDelayPs: number;
  tHoldPs: number;
  source: string;
}

export declare const VERILOG_RTL_PRESETS: readonly VerilogRtlPreset[];