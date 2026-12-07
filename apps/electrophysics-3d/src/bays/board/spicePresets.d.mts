export interface SpicePreset {
  id: string;
  label: string;
  defaultMode: 'op' | 'dcSweep' | 'acBode';
  sweepSource: string;
  probeNode: string;
  startV: number;
  stopV: number;
  fStartHz: number;
  fStopHz: number;
  spice: string;
}

export declare const SPICE_ANALOG_PRESETS: readonly SpicePreset[];
export declare function exportBoardNetlistToSpice(netlist: unknown, supplyV?: number): string;