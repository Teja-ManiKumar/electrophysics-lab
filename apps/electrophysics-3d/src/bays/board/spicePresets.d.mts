export type SpiceAnalysisMode = 'op' | 'dcSweep' | 'acBode' | 'tran' | 'noise' | 'fft' | 'step';
export type SpiceInnerMode = 'op' | 'dcSweep' | 'acBode' | 'tran';

export interface SpicePreset {
  id: string;
  label: string;
  defaultMode: SpiceAnalysisMode;
  sweepSource: string;
  probeNode: string;
  startV: number;
  stopV: number;
  fStartHz: number;
  fStopHz: number;
  tStopS?: number;
  dtS?: number;
  tempC?: number;
  fundamentalHz?: number;
  stepAnalysis?: SpiceInnerMode;
  spice: string;
}

export declare const SPICE_ANALOG_PRESETS: readonly SpicePreset[];
export declare function exportBoardNetlistToSpice(netlist: unknown, supplyV?: number): string;