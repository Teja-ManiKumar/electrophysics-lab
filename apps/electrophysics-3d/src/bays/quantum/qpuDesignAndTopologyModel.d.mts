export interface PauliTermDraft {
  coeffGhz: number;
  pauli: string;
}

export interface ArbitraryHamiltonianDraft {
  nQubits: number;
  terms: PauliTermDraft[];
  initialBasisState: number;
  durationNs: number;
  steps: number;
}

export interface HamiltonianPreset {
  id: string;
  title: string;
  description: string;
  request: ArbitraryHamiltonianDraft;
}

export interface QpuPhysicalDraft {
  transmon: {
    id: string;
    padWUm: number;
    padHUm: number;
    padGapUm: number;
    jjIcNa: number;
    substrateEr: number;
  };
  resonator: {
    lengthMm: number;
    z0Ohm: number;
    couplingCapFf: number;
    qExternal: number;
  };
  couplerCapFf: number;
  cryo: {
    driveLines: number;
    drivePowerDbmAt300k: number;
    totalAttenuationDb: number;
    mixingChamberMk: number;
    mxcCoolingCapacityUw: number;
  };
}

export interface QpuPhysicalPreset {
  id: string;
  title: string;
  description: string;
  request: QpuPhysicalDraft;
}

export interface TopologyCoInventorDraft {
  domain: 'analog_filter_ladder' | 'qpu_coupler_graph';
  seed: number;
  generations: number;
  populationSize: number;
  targetMetric: number;
  maxElements: number;
}

export interface TopologyCoInventorPreset {
  id: string;
  title: string;
  description: string;
  request: TopologyCoInventorDraft;
}

export interface InventionChallengeEntry {
  id: string;
  domain: string;
  title: string;
  payloadKind: string;
}

export const HAMILTONIAN_PRESETS: Readonly<Record<string, HamiltonianPreset>>;
export const QPU_PHYSICAL_PRESETS: Readonly<Record<string, QpuPhysicalPreset>>;
export const TOPOLOGY_COINVENTOR_PRESETS: Readonly<Record<string, TopologyCoInventorPreset>>;
export const INVENTION_CHALLENGES_16: readonly InventionChallengeEntry[];

export function validateHamiltonianDraft(req: ArbitraryHamiltonianDraft): {
  valid: boolean;
  errors: string[];
};

export function validateQpuDesignDraft(req: QpuPhysicalDraft): {
  valid: boolean;
  errors: string[];
};

export function validateTopologyCoInventorDraft(req: TopologyCoInventorDraft): {
  valid: boolean;
  errors: string[];
};