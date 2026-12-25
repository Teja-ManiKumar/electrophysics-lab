/**
 * Wave 9B (#181 / audit Sec. 8, Sec. 13, Sec. 17) —
 * Arbitrary Pauli-String Hamiltonian Presets, Physical Superconducting QPU Layout/EM/Cryo Presets,
 * Topology-Exploring Co-Inventor Presets, Fail-Closed Validators & Invention Challenges 1-16 Registry.
 */

export const HAMILTONIAN_PRESETS = Object.freeze({
  rabi_1q_x: {
    id: 'rabi_1q_x',
    title: '1Q Rabi X-Rotation (pi-Pulse @ 10 ns)',
    description: 'Single-qubit H = 0.025 GHz * X evolving |0> -> |1> at t = 10 ns.',
    request: {
      nQubits: 1,
      terms: [{ coeffGhz: 0.025, pauli: 'X' }],
      initialBasisState: 0,
      durationNs: 10.0,
      steps: 400,
    },
  },
  heisenberg_2q: {
    id: 'heisenberg_2q',
    title: '2Q Heisenberg Exchange (XX + YY + ZZ)',
    description: 'Two-qubit isotropic exchange Hamiltonian evolving |01> -> |10> population transfer.',
    request: {
      nQubits: 2,
      terms: [
        { coeffGhz: 0.02, pauli: 'XX' },
        { coeffGhz: 0.02, pauli: 'YY' },
        { coeffGhz: 0.01, pauli: 'ZZ' },
      ],
      initialBasisState: 1,
      durationNs: 12.5,
      steps: 300,
    },
  },
  tfim_3q_chain: {
    id: 'tfim_3q_chain',
    title: '3Q Transverse-Field Ising Chain (ZZI + IZZ + X)',
    description: 'Three-qubit nearest-neighbor Ising chain with transverse drive fields.',
    request: {
      nQubits: 3,
      terms: [
        { coeffGhz: 0.03, pauli: 'ZZI' },
        { coeffGhz: 0.03, pauli: 'IZZ' },
        { coeffGhz: 0.015, pauli: 'XII' },
        { coeffGhz: 0.015, pauli: 'IXI' },
        { coeffGhz: 0.015, pauli: 'IIX' },
      ],
      initialBasisState: 0,
      durationNs: 16.0,
      steps: 320,
    },
  },
});

export const QPU_PHYSICAL_PRESETS = Object.freeze({
  si_transmon_16line: {
    id: 'si_transmon_16line',
    title: 'Silicon Transmon QPU (16 Drive Lines @ 15 mK)',
    description: '460x190 um Al/Si planar transmon, 4.2 mm CPW readout resonator, 60 dB attenuation stack.',
    request: {
      transmon: {
        id: 'Q0_SI',
        padWUm: 460.0,
        padHUm: 190.0,
        padGapUm: 40.0,
        jjIcNa: 30.0,
        substrateEr: 11.7,
      },
      resonator: {
        lengthMm: 4.2,
        z0Ohm: 50.0,
        couplingCapFf: 5.5,
        qExternal: 9000.0,
      },
      couplerCapFf: 4.0,
      cryo: {
        driveLines: 16,
        drivePowerDbmAt300k: -10.0,
        totalAttenuationDb: 60.0,
        mixingChamberMk: 15.0,
        mxcCoolingCapacityUw: 20.0,
      },
    },
  },
  sapphire_high_q: {
    id: 'sapphire_high_q',
    title: 'High-Q Sapphire Transmon (Purcell-Protected)',
    description: 'Sapphire substrate (er=9.8), higher Q_ext=16000 resonator, conservative 8-line fridge load.',
    request: {
      transmon: {
        id: 'Q1_SAP',
        padWUm: 500.0,
        padHUm: 210.0,
        padGapUm: 45.0,
        jjIcNa: 28.0,
        substrateEr: 9.8,
      },
      resonator: {
        lengthMm: 4.5,
        z0Ohm: 50.0,
        couplingCapFf: 4.2,
        qExternal: 16000.0,
      },
      couplerCapFf: 3.2,
      cryo: {
        driveLines: 8,
        drivePowerDbmAt300k: -12.0,
        totalAttenuationDb: 60.0,
        mixingChamberMk: 12.0,
        mxcCoolingCapacityUw: 20.0,
      },
    },
  },
  cryo_overloaded_128: {
    id: 'cryo_overloaded_128',
    title: 'Cryo Thermal Overload Diagnostic (128 Under-Attenuated Lines)',
    description: 'Stress case that deliberately breaches the 20 uW MXC cooling budget (fail-closed signoff).',
    request: {
      transmon: {
        id: 'Q_OVERLOAD',
        padWUm: 460.0,
        padHUm: 190.0,
        padGapUm: 40.0,
        jjIcNa: 30.0,
        substrateEr: 11.7,
      },
      resonator: {
        lengthMm: 4.2,
        z0Ohm: 50.0,
        couplingCapFf: 5.5,
        qExternal: 9000.0,
      },
      couplerCapFf: 4.0,
      cryo: {
        driveLines: 128,
        drivePowerDbmAt300k: 5.0,
        totalAttenuationDb: 30.0,
        mixingChamberMk: 15.0,
        mxcCoolingCapacityUw: 20.0,
      },
    },
  },
});

export const TOPOLOGY_COINVENTOR_PRESETS = Object.freeze({
  filter_10khz_ladder: {
    id: 'filter_10khz_ladder',
    title: 'Analog Filter Ladder Synthesis (10 kHz Cutoff)',
    description: 'Evolves discrete R/L/C ladder topologies to hit 10 kHz cutoff with minimal stage count.',
    request: {
      domain: 'analog_filter_ladder',
      seed: 42,
      generations: 18,
      populationSize: 14,
      targetMetric: 10000.0,
      maxElements: 6,
    },
  },
  filter_100khz_rf: {
    id: 'filter_100khz_rf',
    title: 'RF LC/RC Filter Ladder Synthesis (100 kHz Cutoff)',
    description: 'Synthesizes compact multi-stage filter topology targeting 100 kHz roll-off.',
    request: {
      domain: 'analog_filter_ladder',
      seed: 101,
      generations: 20,
      populationSize: 16,
      targetMetric: 100000.0,
      maxElements: 5,
    },
  },
  qpu_6q_coupler_graph: {
    id: 'qpu_6q_coupler_graph',
    title: '6-Qubit Low-Crosstalk Coupler Graph Synthesis',
    description: 'Explores connected superconducting qubit coupler graphs minimizing crosstalk and degree.',
    request: {
      domain: 'qpu_coupler_graph',
      seed: 7,
      generations: 16,
      populationSize: 12,
      targetMetric: 6.0,
      maxElements: 10,
    },
  },
});

export const INVENTION_CHALLENGES_16 = Object.freeze([
  { id: 'C01', domain: 'Device Physics', title: 'Template-Free Hysteretic ODE/DAE Memristor Invention', payloadKind: 'componentInventionSim' },
  { id: 'C02', domain: 'Device Physics', title: 'Nonlinear Cubic Varistor with Strict SI Unit Verification', payloadKind: 'componentInventionSim' },
  { id: 'C03', domain: 'Reliability', title: 'Progressive EM + BTI + TDDB Interconnect Aging Cascade', payloadKind: 'progressiveAgingSim' },
  { id: 'C04', domain: 'Analog SPICE', title: 'Template-Free Wheatstone Bridge DC Operating Point', payloadKind: 'spiceAnalyze' },
  { id: 'C05', domain: 'Digital HDL', title: 'Custom Verilog-2005 Synchronous Parity Counter Synthesis + STA', payloadKind: 'logicTimingHdl' },
  { id: 'C06', domain: 'Custom ISA', title: 'Invented 8-Bit Micro-ISA (LOADK/ACCUM/DECJ/DONE) Execution', payloadKind: 'customArchSim' },
  { id: 'C07', domain: 'Custom ISA', title: '32-Bit Pipeline Forwarding-Off RAW Stall & Breakpoint Debugger', payloadKind: 'customArchSim' },
  { id: 'C08', domain: 'Chip Floorplan', title: 'Blank-Chip Multi-Block Die Area, Power Density & Overlap Gate', payloadKind: 'customArchSim' },
  { id: 'C09', domain: 'Silicon Layout', title: 'Freeform 4T CMOS Transmission Gate to Clean SKY130A GDSII', payloadKind: 'freeformLayoutSim' },
  { id: 'C10', domain: 'Silicon Layout', title: 'Freeform Custom NOR2 with Mask-Edit DRC Defect Fail-Closed Check', payloadKind: 'freeformLayoutSim' },
  { id: 'C11', domain: 'PCB Schematic', title: 'Multi-Sheet Hierarchical Schematic Flattening & Custom S-Expression Footprint', payloadKind: 'hierarchicalPcbSystemSim' },
  { id: 'C12', domain: 'PCB Layout', title: 'Non-Rectangular 10-Layer PCB with Cutouts & Matched Diff-Pair Meander', payloadKind: 'hierarchicalPcbSystemSim' },
  { id: 'C13', domain: 'System Hardware', title: 'Multi-Board 3D Enclosure Clearance & AWG Harness IR-Drop Signoff', payloadKind: 'hierarchicalPcbSystemSim' },
  { id: 'C14', domain: 'Quantum Dynamics', title: 'Arbitrary 3-Qubit Transverse-Field Ising Pauli Hamiltonian Evolution', payloadKind: 'arbitraryHamiltonianSim' },
  { id: 'C15', domain: 'Physical QPU', title: 'Superconducting Transmon + CPW Resonator EM Extraction & 15 mK Cryo Budget', payloadKind: 'qpuDesignSim' },
  { id: 'C16', domain: 'Co-Inventor', title: 'Topology-Exploring Discrete Filter Ladder & QPU Coupler Graph Pareto Synthesis', payloadKind: 'topologyCoInventorSim' },
]);

export function validateHamiltonianDraft(req) {
  const errors = [];
  if (!req || typeof req !== 'object') return { valid: false, errors: ['Missing Hamiltonian request'] };
  if (!Number.isInteger(req.nQubits) || req.nQubits < 1 || req.nQubits > 4) {
    errors.push('nQubits must be an integer in 1..4');
  }
  if (!Array.isArray(req.terms) || req.terms.length === 0 || req.terms.length > 64) {
    errors.push('terms must contain 1..64 Pauli terms');
  } else {
    for (const t of req.terms) {
      if (!Number.isFinite(t.coeffGhz)) errors.push('Pauli coeffGhz must be finite');
      const p = String(t.pauli || '').trim().toUpperCase();
      if (p.length !== req.nQubits || !/^[IXYZ]+$/.test(p)) {
        errors.push(`Invalid Pauli string '${t.pauli}' for ${req.nQubits} qubits`);
      }
    }
  }
  if (!Number.isFinite(req.durationNs) || req.durationNs < 0 || req.durationNs > 10000) {
    errors.push('durationNs must be in 0..10000');
  }
  if (!Number.isInteger(req.steps) || req.steps < 1 || req.steps > 4000) {
    errors.push('steps must be an integer in 1..4000');
  }
  return { valid: errors.length === 0, errors };
}

export function validateQpuDesignDraft(req) {
  const errors = [];
  if (!req || typeof req !== 'object' || !req.transmon || !req.resonator || !req.cryo) {
    return { valid: false, errors: ['Missing transmon, resonator, or cryo section'] };
  }
  const { transmon: t, resonator: r, cryo: c } = req;
  if (!(t.padWUm > 0) || !(t.padHUm > 0) || !(t.padGapUm > 0) || !(t.jjIcNa > 0)) {
    errors.push('Transmon pad dimensions and jjIcNa must be > 0');
  }
  if (!(r.lengthMm > 0) || !(r.z0Ohm > 0) || !(r.couplingCapFf > 0) || !(r.qExternal > 0)) {
    errors.push('Resonator length, Z0, couplingCapFf, and Q_ext must be > 0');
  }
  if (!Number.isInteger(c.driveLines) || c.driveLines < 1 || !(c.mixingChamberMk > 0) || !(c.mxcCoolingCapacityUw > 0)) {
    errors.push('Cryo driveLines >= 1 and temperatures/capacities > 0 required');
  }
  return { valid: errors.length === 0, errors };
}

export function validateTopologyCoInventorDraft(req) {
  const errors = [];
  if (!req || typeof req !== 'object') return { valid: false, errors: ['Missing topology Co-Inventor request'] };
  if (req.domain !== 'analog_filter_ladder' && req.domain !== 'qpu_coupler_graph') {
    errors.push(`Unsupported topology domain '${req.domain}'`);
  }
  if (!Number.isInteger(req.generations) || req.generations < 1 || req.generations > 60) {
    errors.push('generations must be in 1..60');
  }
  if (!Number.isInteger(req.populationSize) || req.populationSize < 2 || req.populationSize > 32) {
    errors.push('populationSize must be in 2..32');
  }
  if (!Number.isFinite(req.targetMetric) || req.targetMetric <= 0) {
    errors.push('targetMetric must be finite and > 0');
  }
  if (!Number.isInteger(req.maxElements) || req.maxElements < 2 || req.maxElements > 16) {
    errors.push('maxElements must be in 2..16');
  }
  return { valid: errors.length === 0, errors };
}